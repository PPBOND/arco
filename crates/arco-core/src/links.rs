use std::{collections::HashMap, fs::File, io::Read, path::Path};

use arco_agent_api::ItemDraft;
use arco_proto::{
    ItemKind, LinkConfidence, ThreadParent, ThreadSource, ThreadSummary, ToolCall, ToolContent,
    ToolKind, ToolStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    files,
    transcript::{prompt_prefix, user_text},
};

const LAUNCH_MIN_RUN: i64 = 10_000;
/// A script opens its session right after it starts the agent. Arco can open an empty one in the
/// same folder later, to read the models.
const SCRIPT_START: i64 = 10_000;
pub(crate) const LAUNCH_WINDOW: i64 = 60_000;

#[derive(Default)]
pub(crate) struct Projection {
    pub messages: Vec<IndexedMessage>,
    pub prompt: Option<String>,
    pub calls: Vec<Call>,
    /// The run ended at a refused permission, see [`crate::history::stopped_by_refusal`].
    pub refused: bool,
    /// When the user last wrote.
    pub prompted_at: Option<i64>,
}

pub(crate) struct IndexedMessage {
    pub item_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Call {
    pub id: String,
    pub targets: Vec<String>,
    pub ids: Vec<String>,
    command: String,
    cwd: Option<String>,
    pub start: Option<i64>,
    end: Option<i64>,
    #[serde(default)]
    activity: bool,
    #[serde(default)]
    pub(crate) launch: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) retained_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) processes: Vec<(String, i64)>,
}

impl Call {
    pub(crate) fn restore_launch(&mut self, earlier: Self) {
        if (self.start.is_none() || self.start == earlier.start)
            && self.targets == earlier.targets
            && (self.launch && earlier.launch || !self.targets.is_empty())
            && self.id == earlier.id
            && self.command == earlier.command
            && self.cwd == earlier.cwd
        {
            self.start = earlier.start;
            if self
                .end
                .zip(self.start)
                .is_some_and(|(end, start)| end < start)
            {
                self.end = earlier.end;
            }
            if self.processes.is_empty() {
                self.processes = earlier.processes;
            }
        }
    }

    /// A running command can be a script that starts an agent. Its processes are the evidence.
    pub(crate) fn awaiting_process(&self) -> bool {
        self.launch
            && !self.retained_only
            && self.end.is_none()
            && self.ids.is_empty()
            && self.start.is_some()
    }

    /// The process that this command left running and that can own `child`.
    fn launched_agent(&self, child: &ThreadSummary, within: i64) -> bool {
        child.created_at.is_some_and(|created| {
            self.processes.iter().any(|(agent, birth)| {
                agent == &child.agent_id && (0..=within).contains(&created.saturating_sub(*birth))
            })
        })
    }

    pub(crate) fn observe_processes(&mut self, processes: &[(String, i64)]) {
        let Some(start) = self.start else { return };
        self.processes = processes
            .iter()
            .filter(|(_, birth)| {
                // On Unix the boot epoch can be rounded down to the preceding second.
                *birth >= start.saturating_sub(1000)
                    && *birth <= start.saturating_add(LAUNCH_WINDOW)
            })
            .take(32)
            .cloned()
            .collect();
    }
}

type Entry<'a> = (
    &'a str,
    &'a ItemKind,
    Option<i64>,
    Option<&'a str>,
    Option<(Option<&'a str>, i64)>,
    Vec<String>,
);
#[path = "links/projection.rs"]
mod projection;
use projection::CallLog;
impl Projection {
    pub fn from_items<'a>(
        summary: &ThreadSummary,
        items: impl DoubleEndedIterator<Item = (&'a str, &'a ItemKind, Option<i64>, Option<&'a str>)>,
        native_children: Option<&HashMap<String, Vec<String>>>,
    ) -> Self {
        let mut next = None;
        Self::from_entries(
            summary,
            items.rev().map(|(id, kind, ts, turn)| {
                let following = next;
                if let Some(ts) = ts {
                    next = Some((turn, ts));
                }
                (id, kind, ts, turn, following, Vec::new())
            }),
            native_children,
        )
    }

    pub(crate) fn from_entries<'a>(
        summary: &ThreadSummary,
        items: impl Iterator<Item = Entry<'a>>,
        native_children: Option<&HashMap<String, Vec<String>>>,
    ) -> Self {
        let mut projection = Self::default();
        // Entries arrive newest first. Remember the oldest nonempty user message
        // by index so a long transcript copies only one prompt prefix.
        let mut prompt_index = None;
        let mut log = CallLog::default();
        for (position, entry) in items.enumerate() {
            let (item_id, kind, ts, ..) = entry;
            if arco_agent_api::blocking::cancelled() {
                return Self::default();
            }
            match kind {
                ItemKind::UserMessage { content, .. } => {
                    projection.prompted_at = projection.prompted_at.or(ts);
                    let text = user_text(content);
                    if !text.trim().is_empty() {
                        prompt_index = Some(projection.messages.len());
                        projection.messages.push(IndexedMessage {
                            item_id: item_id.into(),
                            text: text.into_owned(),
                        });
                    }
                }
                ItemKind::AgentMessage { text, .. } if !text.trim().is_empty() => {
                    projection.messages.push(IndexedMessage {
                        item_id: item_id.into(),
                        text: text.clone(),
                    });
                }
                ItemKind::ToolCall(tool) => {
                    log.observe(position, summary, entry, tool, native_children)
                }
                _ => {}
            }
        }
        if !log.finish(&mut projection) {
            return Self::default();
        }
        projection.prompt =
            prompt_index.map(|index| prompt_prefix(&projection.messages[index].text));
        projection
    }

    pub fn from_history(summary: &ThreadSummary, items: &[ItemDraft]) -> Self {
        Self::from_items(
            summary,
            items.iter().map(|item| {
                (
                    item.id.as_str(),
                    &item.kind,
                    item.ts,
                    item.turn_id.as_deref(),
                )
            }),
            None,
        )
    }

    pub fn try_from_history(
        summary: &ThreadSummary,
        items: &[ItemDraft],
    ) -> arco_agent_api::Result<Self> {
        arco_agent_api::blocking::check()?;
        let projection = Self::from_history(summary, items);
        arco_agent_api::blocking::check()?;
        Ok(projection)
    }
}

pub(crate) fn eligible(summary: &ThreadSummary) -> bool {
    matches!(summary.source, ThreadSource::Exec | ThreadSource::Unknown)
}

/// An ACP session belongs to a person's client or to a script. Nothing in it says which, so
/// only a process of the parent links it.
pub(crate) fn may_be_scripted(summary: &ThreadSummary) -> bool {
    summary.source == ThreadSource::Cli
        && !summary.internal
        && summary
            .origin
            .as_deref()
            .is_some_and(|origin| origin.ends_with(" acp"))
}

pub(crate) struct Matcher<'a> {
    child: &'a ThreadSummary,
    hint: Option<&'a str>,
    prompt: Option<String>,
    best: Option<(u8, ThreadParent, bool)>,
    ambiguous: bool,
}

impl<'a> Matcher<'a> {
    pub fn new(child: &'a ThreadSummary, hint: Option<&'a str>, prompt: Option<&str>) -> Self {
        Self {
            child,
            hint,
            prompt: prompt.map(normalized).filter(|prompt| !prompt.is_empty()),
            best: None,
            ambiguous: false,
        }
    }

    #[cfg(test)]
    pub fn consider(&mut self, parent: String, call: &Call) {
        self.consider_with_workspace_reads(parent, call, true);
    }

    pub fn consider_with_workspace_reads(
        &mut self,
        parent: String,
        call: &Call,
        workspace_reads: bool,
    ) {
        let prompt = self.prompt.as_deref();
        let direct = score(self.child, self.hint, prompt, None, &parent, call);
        let matched = if workspace_reads
            && direct.is_none_or(|(rank, _)| rank < 2)
            && !call.targets.is_empty()
            && prompt.is_some()
            && eligible(self.child)
        {
            stdin(&call.command, call.cwd.as_deref())
                .and_then(|input| score(self.child, self.hint, prompt, Some(&input), &parent, call))
                .or(direct)
        } else {
            direct
        };
        let Some((mut rank, confidence)) = matched else {
            return;
        };
        // Keep native receipts and whole-prompt matches above indirect evidence.
        rank *= 2;
        let mut sufficient = true;
        if confidence == LinkConfidence::Heuristic
            && let Some(file) = task_file(&call.command)
        {
            if prompt.is_some_and(|p| mentions_task_file(p, &file)) {
                rank += 1;
            } else if call.targets.is_empty() {
                // A runtime may serve multiple sessions. Descendants can corroborate
                // a unique launch, but can never break a tie between commands.
                sufficient = prompt.is_none() && call.launched_agent(self.child, 4000);
            }
        }
        let candidate = ThreadParent {
            delegated: false,
            thread_id: parent,
            call_id: Some(call.id.clone()),
            confidence,
        };
        match &self.best {
            Some((best, ..)) if *best > rank => {}
            Some((best, current, _)) if *best == rank => self.ambiguous |= *current != candidate,
            _ => {
                self.best = Some((rank, candidate, sufficient));
                self.ambiguous = false;
            }
        }
    }

    pub fn finish(self) -> Option<ThreadParent> {
        if let Some((_, candidate, true)) = self.best.filter(|_| !self.ambiguous) {
            return Some(candidate);
        }
        self.hint.map(|hint| ThreadParent {
            delegated: false,
            thread_id: hint.into(),
            call_id: None,
            confidence: LinkConfidence::Exact,
        })
    }
}

fn score(
    child: &ThreadSummary,
    hint: Option<&str>,
    prompt: Option<&str>,
    stdin: Option<&str>,
    parent: &str,
    call: &Call,
) -> Option<(u8, LinkConfidence)> {
    if parent == child.id
        || hint.is_some_and(|hint| hint != parent)
        || (!call.targets.is_empty() && !call.targets.contains(&child.agent_id))
        // An agent reports a child of its own once it has created it.
        || (!call.activity
            && child
                .created_at
                .zip(call.start)
                .is_some_and(|(child, call)| child < call))
    {
        return None;
    }
    let explicit = hint == Some(parent);
    if call.ids.iter().any(|id| {
        if id.contains(':') {
            id == &child.id
        } else {
            id.eq_ignore_ascii_case(&child.native_id)
        }
    }) && (explicit
        || matches!(
            child.source,
            ThreadSource::Exec | ThreadSource::Cli | ThreadSource::Unknown
        ) && (!call.targets.is_empty() || child.created_at.zip(call.start).is_some()))
    {
        return Some((if call.activity { 4 } else { 5 }, LinkConfidence::Exact));
    }
    if call.activity || call.ids.iter().any(|id| id.contains(':')) {
        return None;
    }
    let cwd_matches = same_workspace(child, call);
    if call.targets.is_empty() {
        let launched = in_launch_window(call, cwd_matches, child);
        return match (launched, explicit) {
            (true, true) => Some((3, LinkConfidence::Exact)),
            (true, false)
                if eligible(child)
                    || (may_be_scripted(child) && call.launched_agent(child, SCRIPT_START)) =>
            {
                Some((1, LinkConfidence::Heuristic))
            }
            _ => None,
        };
    }
    if !explicit && !eligible(child) {
        return None;
    }
    if prompt.is_some_and(|prompt| {
        normalized(&call.command).contains(prompt)
            || stdin.is_some_and(|input| normalized(input).contains(prompt))
    }) {
        return Some(if explicit {
            (3, LinkConfidence::Exact)
        } else {
            (2, LinkConfidence::Prompt)
        });
    }
    match_confidence(explicit, child, cwd_matches, call)
}

fn match_confidence(
    explicit: bool,
    child: &ThreadSummary,
    cwd_matches: bool,
    call: &Call,
) -> Option<(u8, LinkConfidence)> {
    if (explicit || eligible(child))
        && cwd_matches
        && child
            .created_at
            .zip(call.start)
            .is_some_and(|(started, call_start)| {
                started
                    <= call
                        .end
                        .unwrap_or(call_start.saturating_add(15 * 60 * 1000))
            })
    {
        return Some(if explicit {
            (3, LinkConfidence::Exact)
        } else {
            (1, LinkConfidence::Heuristic)
        });
    }
    None
}

fn same_workspace(child: &ThreadSummary, call: &Call) -> bool {
    child
        .cwd
        .as_ref()
        .zip(call.cwd.as_ref())
        .is_some_and(|(left, right)| {
            if cfg!(windows) {
                left.eq_ignore_ascii_case(right)
            } else {
                left == right
            }
        })
}

fn in_launch_window(call: &Call, cwd_matches: bool, child: &ThreadSummary) -> bool {
    call.launch
        && cwd_matches
        && child
            .created_at
            .zip(call.start)
            .is_some_and(|(created, start)| {
                created <= start.saturating_add(LAUNCH_WINDOW)
                    && call.end.is_none_or(|end| created <= end)
            })
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn stdin(command: &str, cwd: Option<&str>) -> Option<String> {
    let words = shell_words(command);
    let file = words
        .windows(2)
        .find_map(|pair| (pair[0].0 == "<" && !pair[0].1 && pair[1].0 != "<").then_some(&pair[1].0))
        .or_else(|| {
            words.windows(3).find_map(|parts| {
                (matches!(parts[0].0.as_str(), "cat" | "Get-Content" | "type") && parts[2].0 == "|")
                    .then_some(&parts[1].0)
            })
        })?;
    let cwd = Path::new(cwd?).canonicalize().ok()?;
    let path = cwd.join(file).canonicalize().ok()?;
    if !path.starts_with(&cwd) || !path.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(128 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

#[path = "links/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "links/invocations.rs"]
mod invocations;
pub(crate) use invocations::background_shell;
pub(crate) use invocations::output_ids;
pub(crate) use invocations::shell_reference;
use invocations::*;
