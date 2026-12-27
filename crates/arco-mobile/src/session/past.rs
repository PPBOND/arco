//! What came before the open thread. Once another model, account or agent took over, a
//! conversation lies in several threads, or in several parts of one, and `threads.open` reads
//! only the one that is open. The parts before it load page by page into the same rows, each with
//! a row at its end that says who took over.
use super::*;
use crate::view::rows;
use arco_proto::conversation::{ModelTarget, Row, TimelinePage};

const PAGE: u64 = 40;
/// The row on top that says why the last page did not come.
const FAILED: &str = "EarlierFailed";

/// The oldest loaded part.
struct Part {
    seq: i64,
    thread: String,
    model: String,
    /// Where it lies in its thread, without the end. Unknown to an older host.
    range: Option<(u64, u64)>,
    /// Where its next page ends.
    before: Option<u64>,
    more: bool,
}

#[derive(Default)]
enum Next {
    /// The host knows no earlier part, or none that is not loaded.
    #[default]
    Nothing,
    Ask,
    Page(Box<TimelinePage>),
}

#[derive(Default)]
pub(super) struct Past {
    /// The host answered about this thread.
    asked: bool,
    /// It could not answer, so nobody knows yet whether something came before.
    unanswered: bool,
    revision: Option<u64>,
    /// The present part begins with this ordinal of the open thread.
    pub first: u64,
    oldest: Option<Part>,
    next: Next,
    texts: usize,
    /// What the models are called, by agent and model.
    names: Option<HashMap<(String, String), String>>,
}

impl Past {
    fn more(&self) -> bool {
        self.unanswered
            || self.oldest.as_ref().is_some_and(|part| part.more)
            || !matches!(self.next, Next::Nothing)
    }
}

fn mark(seq: i64) -> String {
    format!("past:{seq}:")
}

fn is_past(row: &Entry) -> bool {
    row.id.starts_with("past:")
}

/// The name of the program that an agent runs on. An agent that the user added has its program's
/// name, a dash and 16 hex digits for an ID.
fn program(agent: &str) -> &str {
    let program = agent
        .rsplit_once('-')
        .filter(|(_, id)| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .map_or(agent, |(program, _)| program);
    match program {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "pi" => "Pi",
        _ => program,
    }
}

impl Session {
    /// The agents' names by ID, for rows that quote them.
    pub(super) fn agent_name(&self, id: &str) -> String {
        let known = self.view.agents.iter().find(|agent| agent.id == id);
        known.map_or_else(|| program(id).to_owned(), |agent| agent.title.clone())
    }

    pub(super) fn rows(&self, item: Item) -> Vec<Entry> {
        rows(item, |id| self.agent_name(id))
    }

    /// Puts a new snapshot's rows below the ones that were loaded before it, so that a reader
    /// further up finds them there. They go if the snapshot does not go on from them.
    pub(super) fn keep_rows(&mut self, fresh: Vec<Entry>, has_more: bool, before: u64) {
        let old = std::mem::take(&mut self.view.items);
        let own = old
            .iter()
            .take_while(|row| is_past(row) || row.title == FAILED)
            .count();
        let joint = fresh
            .first()
            .filter(|_| has_more)
            .and_then(|first| old[own..].iter().position(|row| row.id == first.id));
        self.view.items = match joint {
            Some(at) => old.into_iter().take(own + at).chain(fresh).collect(),
            None => {
                self.before = before;
                self.own_more = has_more && before > self.past.first;
                if self.own_more {
                    // Rows between are missing, so the parts load again after them.
                    self.forget_past();
                    fresh
                } else {
                    old.into_iter().take(own).chain(fresh).collect()
                }
            }
        };
        self.view.older = self.own_more || self.past.more();
        if !self.view.older {
            // The host has answered meanwhile that there is nothing to try again for.
            self.view.items.retain(|row| row.title != FAILED);
        }
    }

    pub(super) fn forget_past(&mut self) {
        let Past { names, first, .. } = std::mem::take(&mut self.past);
        self.past = Past {
            names,
            first,
            ..Past::default()
        };
    }

    /// Asks what came before the thread, until the host has answered once. One that does not know the
    /// method leaves the thread as it is.
    async fn check_past(&mut self) -> Result<()> {
        if self.past.asked {
            return Ok(());
        }
        let failed = match self.part(None).await {
            Ok(page) => {
                self.begin_past(page);
                None
            }
            // The method is unknown, or not for paired devices. An internal error is the same
            // `Failure`, but it says nothing about the conversation.
            Err(Failure::StaleView | Failure::PermissionDenied)
                if matches!(
                    self.refusal.as_str(),
                    "not_found" | "bad_request" | "unauthorized"
                ) =>
            {
                None
            }
            Err(error @ (Failure::TransportClosed | Failure::TooLarge)) => Some(error),
            Err(_) => Some(Failure::Busy),
        };
        self.past.asked = failed.is_none();
        self.past.unanswered = failed.is_some();
        failed.map_or(Ok(()), Err)
    }

    /// The same for a thread that shows without the answer. The next snapshot asks again, and until
    /// then the reader can, with the button for earlier messages.
    pub(super) async fn try_past(&mut self) -> Result<()> {
        match self.check_past().await {
            Err(Failure::TransportClosed) => Err(Failure::TransportClosed),
            _ => Ok(()),
        }
    }

    fn begin_past(&mut self, page: Option<TimelinePage>) {
        let Some(page) = page else {
            return;
        };
        if self.past.revision.is_none() {
            self.past.first = page.first;
            self.past.next = Next::Page(Box::new(page));
        }
    }

    /// The latest earlier part, or the last one up to `segment`. Its items are read by its range, so
    /// the host can leave out its texts. An older host knows no `boundsOnly` and sends them, and one
    /// that tells no range either has nothing else.
    async fn part(&mut self, segment: Option<i64>) -> Result<Option<TimelinePage>> {
        let mut params = json!({"threadId":self.view.thread,"boundsOnly":true});
        if let Some(segment) = segment {
            params["revision"] = json!(self.past.revision);
            params["segment"] = json!(segment);
        }
        self.rpc("conversations.timeline", params).await
    }

    /// The next page of texts of a part without a range.
    async fn part_texts(
        &mut self,
        segment: i64,
        before: Option<u64>,
    ) -> Result<Option<TimelinePage>> {
        let params = json!({"threadId":self.view.thread,"revision":self.past.revision,
            "segment":segment,"before":before});
        self.rpc("conversations.timeline", params).await
    }

    pub(super) async fn earlier(&mut self) -> Result<()> {
        self.view.items.retain(|row| row.title != FAILED);
        let result = if self.own_more {
            self.own_page().await
        } else {
            let mut result = self.past_page().await;
            if result == Err(Failure::Busy) && self.past.revision.is_some() {
                // The conversation changed, so its parts are read again from the latest one.
                self.forget_past();
                self.view.items.retain(|row| !is_past(row));
                result = match self.check_past().await {
                    Ok(()) => self.past_page().await,
                    Err(error) => Err(error),
                };
            }
            result
        };
        self.view.older = self.own_more || self.past.more();
        match result {
            Err(
                error @ (Failure::Busy
                | Failure::TooLarge
                | Failure::PermissionDenied
                | Failure::StaleView),
            ) => {
                self.view.older = true;
                let failed = Entry::new("earlier-failed", FAILED, format!("{error:?}"));
                self.view.items.insert(0, failed);
                Ok(())
            }
            result => result,
        }
    }

    async fn own_page(&mut self) -> Result<()> {
        let params = json!({"threadId":self.view.thread,"before":self.before,"snapshotSeq":self.snapshot_seq,
            "limit":PAGE,"deferTerminalOutput":true,"deferImages":true});
        let page = match self.rpc::<ThreadItemsResult>("threads.items", params).await {
            Err(Failure::StaleView) => {
                // Ordinals were given again, so nothing loaded can stay.
                self.view.items.clear();
                self.forget_past();
                return self.refresh().await;
            }
            page => page?,
        };
        self.own_more = page.has_more;
        self.before = page.items.first().map_or(0, |i| i.ordinal);
        self.own_more &= self.before > self.past.first;
        let known: std::collections::HashSet<_> =
            self.view.items.iter().map(|i| i.id.as_str()).collect();
        let older: Vec<_> = page
            .items
            .into_iter()
            .filter(|i| i.ordinal >= self.past.first && !known.contains(i.id.as_str()))
            .flat_map(|item| self.rows(item))
            .collect();
        self.view.items.splice(0..0, older);
        if !self.own_more {
            self.try_past().await?;
        }
        Ok(())
    }

    /// Reads back until rows come or nothing is left.
    async fn past_page(&mut self) -> Result<()> {
        self.check_past().await?;
        loop {
            if self.past.oldest.as_ref().is_some_and(|part| part.more) {
                if self.part_page().await? {
                    break;
                }
                continue;
            }
            match std::mem::replace(&mut self.past.next, Next::Ask) {
                Next::Nothing => {
                    self.past.next = Next::Nothing;
                    return Ok(());
                }
                Next::Ask => self.next_part().await?,
                Next::Page(page) => {
                    if self.begin_part(*page).await? {
                        break;
                    }
                }
            }
        }
        // Asked now, the top of the conversation offers nothing where nothing is.
        if matches!(self.past.next, Next::Ask)
            && self.past.oldest.as_ref().is_some_and(|part| !part.more)
        {
            let _ = self.next_part().await;
        }
        Ok(())
    }

    async fn next_part(&mut self) -> Result<()> {
        let Some(seq) = self.past.oldest.as_ref().map(|part| part.seq) else {
            self.past.next = Next::Nothing;
            return Ok(());
        };
        let page = self.part(Some(seq - 1)).await?;
        self.past.next = page.map_or(Next::Nothing, |page| Next::Page(Box::new(page)));
        Ok(())
    }

    /// Puts a part in front: the row that says who took over, and the texts of an older host.
    async fn begin_part(&mut self, page: TimelinePage) -> Result<bool> {
        let (thread, start, agent, model) = match &self.past.oldest {
            Some(next) => {
                let agent = next.thread.split(':').next().unwrap_or_default();
                let start = next.range.map(|range| range.0);
                (
                    next.thread.clone(),
                    start,
                    agent.to_owned(),
                    next.model.clone(),
                )
            }
            None => (
                self.view.thread.clone(),
                Some(self.past.first),
                self.thread_agent.clone(),
                self.thread_model.clone(),
            ),
        };
        let seq = page.page.segment;
        // What a thread holds between two parts that follow each other in it belongs to the
        // earlier one.
        let follows = start.filter(|_| thread == page.page.thread_id);
        let range = page.start.zip(page.end);
        let range = range.map(|(first, end)| (first, follows.map_or(end, |next| end.max(next))));
        let more = range.is_some_and(|(first, end)| end > first);
        let empty = !more && page.page.rows.is_empty();
        let model = self.model_name(&agent, model).await;
        let name = self.agent_name(&agent);
        let who = if model.is_empty() {
            name
        } else {
            format!("{name} · {model}")
        };
        self.view
            .items
            .insert(0, Entry::new(mark(seq), "Takeover", who));
        if empty {
            self.note(seq, "EmptyPart");
        }
        self.past.revision = Some(page.revision);
        self.past.next = if page.next.is_none() {
            Next::Nothing
        } else {
            Next::Ask
        };
        self.past.texts = 0;
        self.past.oldest = Some(Part {
            seq,
            thread: page.page.thread_id,
            model: page.model.unwrap_or_default(),
            range,
            before: range.map(|range| range.1),
            more,
        });
        Ok(range.is_none() && self.add_texts(page.page.rows, page.page.before))
    }

    fn note(&mut self, seq: i64, kind: &str) {
        let note = Entry::new(mark(seq) + "note", kind, "");
        self.view.items.insert(0, note);
    }

    /// The next page of the oldest part. True if it brought rows.
    async fn part_page(&mut self) -> Result<bool> {
        let Some(part) = &self.past.oldest else {
            return Ok(false);
        };
        let (seq, before) = (part.seq, part.before);
        let Some((start, end)) = part.range else {
            let page = self.part_texts(seq, before).await?;
            let (rows, next) = page.map_or_else(Default::default, |p| (p.page.rows, p.page.before));
            return Ok(self.add_texts(rows, next));
        };
        let before = before.unwrap_or(end);
        let params = json!({"threadId":part.thread,"before":before,"limit":PAGE,
            "deferTerminalOutput":true,"deferImages":true});
        let page = match self.rpc::<ThreadItemsResult>("threads.items", params).await {
            // The thread was deleted or lost.
            Err(Failure::StaleView) => {
                if let Some(part) = &mut self.past.oldest {
                    part.more = false;
                }
                self.note(seq, "GonePart");
                return Ok(false);
            }
            page => page?,
        };
        let read = page.items.len();
        let items: Vec<_> = page
            .items
            .into_iter()
            .filter(|item| item.ordinal >= start && item.ordinal < before)
            .collect();
        let first = items.first().map(|item| item.ordinal);
        if let Some(part) = &mut self.past.oldest {
            part.more =
                page.has_more && items.len() == read && first.is_some_and(|first| first > start);
            part.before = first.or(part.before);
        }
        let rows: Vec<_> = items.into_iter().flat_map(|item| self.rows(item)).collect();
        Ok(self.add_rows(seq, rows))
    }

    fn add_texts(&mut self, texts: Vec<Row>, before: Option<u64>) -> bool {
        let Some(part) = &mut self.past.oldest else {
            return false;
        };
        part.more = before.is_some_and(|before| part.before.is_none_or(|last| before < last));
        part.before = before;
        let seq = part.seq;
        // They count down, for pages come from the latest one back.
        self.past.texts += texts.len();
        let first = usize::MAX - self.past.texts;
        let rows = texts
            .into_iter()
            .zip(first..)
            .map(|(Row { role, text }, at)| {
                let kind = match role.as_str() {
                    "User" => "You",
                    role if role.starts_with("Assistant") => "Agent",
                    _ => "Notice",
                };
                Entry::new(format!("text-{at}"), kind, text)
            });
        let rows = rows.collect();
        self.add_rows(seq, rows)
    }

    /// IDs are unique within one thread only, so rows of a part carry its number.
    fn add_rows(&mut self, seq: i64, mut rows: Vec<Entry>) -> bool {
        let mark = mark(seq);
        for row in &mut rows {
            row.id.insert_str(0, &mark);
        }
        let any = !rows.is_empty();
        self.view.items.splice(0..0, rows);
        any
    }

    /// What the agent calls the model. The host answers that from what it has stored and starts
    /// no agent for it.
    async fn model_name(&mut self, agent: &str, model: String) -> String {
        if self.past.names.is_none() {
            let list = self
                .rpc::<Vec<ModelTarget>>("conversations.targets", json!({"cwd":self.view.project}))
                .await
                .unwrap_or_default();
            let name = |target: ModelTarget| {
                let target = target.target;
                ((target.agent_id, target.model), target.label)
            };
            self.past.names = Some(list.into_iter().map(name).collect());
        }
        let names = self.past.names.as_ref();
        let known = names.and_then(|names| names.get(&(agent.to_owned(), model.clone())));
        known.cloned().unwrap_or(model)
    }
}
