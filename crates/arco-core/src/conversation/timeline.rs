use super::{
    AgentError, Arc, BTreeMap, ContentBlock, Core, ErrorCode, ItemKind, OptionalExtension, Page,
    Result, Row, ThreadSummary, bad_request, internal, params, prior_prefixes, same_source,
    scoped_history, source_scope, verified_prefix,
};
use arco_proto::rpc::{ThreadItemsParams, ThreadItemsResult};

/// How many bytes of messages a page of the timeline has at most. One that is longer comes alone.
const PAGE_BYTES: usize = 512 * 1024;
const PAGE_ROWS: usize = 48;
/// How much of a message an excerpt shows, in characters.
const EXCERPT: usize = 4096;
/// Tells that a page is not from the agent's own record. The desktop translates these words.
pub(super) const RETAINED: &str =
    "Only an excerpt is here, because the original record could not be read";

struct Segment {
    root: String,
    revision: u64,
    first: u64,
    seq: i64,
    id: String,
    model: Option<String>,
    start: u64,
    end: u64,
    has_previous: bool,
    current: i64,
}

impl Core {
    pub(crate) async fn bindings(
        self: &Arc<Self>,
        ids: Vec<String>,
    ) -> Result<Vec<arco_proto::conversation::Binding>> {
        if ids.len() > 500 {
            return Err(bad_request("Too many conversation members"));
        }
        self.ledger_ready().await;
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| self.managed_thread(id) && !self.thread_deleted(id))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let core = self.clone();
        self.ledger(move |db| {
            let mut stmt = db
                .prepare_cached(
                    "SELECT DISTINCT r.root,r.active,r.revision,m.thread
                 FROM json_each(?1) j JOIN member seed ON seed.thread=j.value
                 JOIN route r ON r.root=seed.root JOIN member m ON m.root=r.root",
                )
                .map_err(internal)?;
            let mut groups = BTreeMap::new();
            let mut rows = stmt
                .query([serde_json::to_string(&ids).map_err(internal)?])
                .map_err(internal)?;
            while let Some(row) = rows.next().map_err(internal)? {
                let root: String = row.get(0).map_err(internal)?;
                let active: String = row.get(1).map_err(internal)?;
                let revision: u64 = row.get(2).map_err(internal)?;
                let thread: String = row.get(3).map_err(internal)?;
                if core.thread_deleted(&active) || core.thread_deleted(&thread) {
                    continue;
                }
                groups
                    .entry(root.clone())
                    .or_insert(arco_proto::conversation::Binding {
                        root,
                        active,
                        revision,
                        members: Vec::new(),
                    })
                    .members
                    .push(thread);
            }
            Ok(groups.into_values().collect())
        })
        .await
    }

    pub(crate) async fn timeline_page(
        self: &Arc<Self>,
        p: arco_proto::conversation::TimelineRequest,
    ) -> Result<Option<arco_proto::conversation::TimelinePage>> {
        use arco_proto::conversation::TimelinePage;
        self.check_thread_visible(&p.thread_id)?;
        if !self.membership_ready(&p.thread_id).await {
            return Ok(None);
        }
        let segment = {
            // A rollback counts the version up before it changes the history. Nobody may take the
            // earlier messages for those of the new version.
            let _history = self.history_edits.read().await;
            self.previous_segment(p.thread_id.clone(), p.segment)
                .await?
        };
        let Some(mut segment) = segment else {
            return Ok(None);
        };
        if p.revision.is_some_and(|v| v != segment.revision) {
            return Err(AgentError::new(ErrorCode::Busy, "Timeline changed"));
        }
        let noted = (segment.start, Some(segment.end));
        let (start, end) = self.counted_range(&segment.id, segment.seq, noted).await?;
        (segment.start, segment.end) = (start, end.unwrap_or(segment.end));
        let noted = (segment.first, None);
        let current = self.counted_range(&p.thread_id, segment.current, noted);
        segment.first = current.await?.0;
        let page = self.history_segment(&segment, p).await?;
        let Segment {
            root,
            revision,
            first,
            seq,
            model,
            start,
            end,
            has_previous,
            ..
        } = segment;
        let next = if page.before.is_some() {
            Some(seq)
        } else if has_previous {
            Some(seq - 1)
        } else {
            None
        };
        Ok(Some(TimelinePage {
            root,
            revision,
            first,
            model,
            next,
            page,
            start: Some(start),
            end: Some(end),
        }))
    }

    async fn previous_segment(
        self: &Arc<Self>,
        active: String,
        requested: Option<i64>,
    ) -> Result<Option<Segment>> {
        self
            .ledger(move |db| {
                db.query_row(
                    "SELECT r.root,coalesce((SELECT value FROM history_version WHERE root=r.root),0),cur.first,s.seq,s.thread,s.model,s.first,s.last,
                 EXISTS(SELECT 1 FROM segment e WHERE e.root=r.root AND e.seq<s.seq),cur.seq
                 FROM route r JOIN member m ON r.root=m.root
                 JOIN segment cur ON cur.root=r.root AND cur.last IS NULL AND cur.thread=r.active
                 JOIN segment s ON s.root=r.root AND s.seq<cur.seq
                 WHERE m.thread=?1 AND r.active=?1 AND (?2 IS NULL OR s.seq<=?2)
                 ORDER BY s.seq DESC LIMIT 1",
                    params![active, requested],
                    |row| {
Ok(Segment{
root:row.get(0)?,
revision:row.get(1)?,
first:row.get(2)?,
seq:row.get(3)?,
id:row.get(4)?,
model:row.get(5)?,
start:row.get(6)?,
end:row.get(7)?,
has_previous:row.get(8)?,
current:row.get(9)?,
})
                    },
                )
                .optional()
                .map_err(internal)
            })
            .await
    }

    async fn history_segment(
        self: &Arc<Self>,
        segment: &Segment,
        p: arco_proto::conversation::TimelineRequest,
    ) -> Result<Page> {
        let id = &segment.id;
        let mut page = Page {
            thread_id: id.clone(),
            segment: segment.seq,
            before: None,
            rows: Vec::new(),
        };
        if p.bounds_only == Some(true) || self.thread_deleted(id) {
            return Ok(page);
        }
        let range = (segment.start, segment.end.min(p.before.unwrap_or(u64::MAX)));
        let agent = id.split_once(':').map_or("", |(agent, _)| agent);
        let items = if crate::history::is_codex(agent) || self.sessions.get(id).is_some() {
            self.thread_page(Self::items_before(id, range.1)).await?
        } else {
            let summary = self.handoff_sample(id, 0, false).await?.thread;
            let account = self.detected_account(&summary.agent_id).await;
            let original = self
                .original_page(&summary, account.as_deref(), range.1)
                .await;
            let original = original.unwrap_or_else(|error| {
                self.home.log(&format!(
                    "Showing an excerpt of {id} ({:?}): {error}",
                    error.code
                ));
                None
            });
            let Some(items) = original else {
                let newest = p.before.is_none();
                self.fill_scoped_history(&mut page, summary, account, range, newest)
                    .await?;
                return Ok(page);
            };
            items
        };
        let key = id.clone();
        let prefixes = self.ledger(move |db| prior_prefixes(db, &key)).await?;
        (page.rows, page.before) = Self::rows_within(items, range, &prefixes, true)?;
        page.rows.retain(|r| r.role != "Handoff");
        Ok(page)
    }

    /// What the agent itself has kept of a session that is not open. That can be the record of
    /// another account by now, or gone. Then only the excerpt tells what the conversation had.
    async fn original_page(
        self: &Arc<Self>,
        summary: &ThreadSummary,
        account: Option<&str>,
        before: u64,
    ) -> Result<Option<ThreadItemsResult>> {
        let scope = source_scope(summary, account)?;
        let key = summary.id.clone();
        if !self.ledger(move |db| same_source(db, &key, &scope)).await? {
            return Ok(None);
        }
        self.stored_page(&summary.id, before, PAGE_ROWS).await
    }

    /// `newest` is the page that a reader gets first. It says what the excerpt lacks.
    async fn fill_scoped_history(
        self: &Arc<Self>,
        page: &mut Page,
        summary: ThreadSummary,
        account: Option<String>,
        (start, end): (u64, u64),
        newest: bool,
    ) -> Result<()> {
        let history = self
            .ledger(move |db| scoped_history(db, &summary, account.as_deref()))
            .await?;
        if let Some((mut rows, notes)) = history {
            rows.retain(|s| s.ordinal >= start && s.ordinal < end);
            rows.sort_by_key(|s| (s.ordinal, s.occurrence));
            let mut bytes = 0;
            let fits = rows.iter().rev().take(PAGE_ROWS).take_while(|s| {
                bytes += s.text.len();
                bytes <= PAGE_BYTES
            });
            let first = rows.len() - fits.count().clamp(rows.len().min(1), rows.len());
            if first > 0 {
                let cutoff = rows[first].ordinal;
                rows.retain(|s| s.ordinal >= cutoff);
                page.before = Some(cutoff);
            }
            page.rows = rows
                .into_iter()
                .map(|s| Row {
                    role: s.kind,
                    text: s.text,
                })
                .collect();
            let notes = std::iter::once(RETAINED.to_owned()).chain(notes);
            page.rows.extend(notes.filter(|_| newest).map(|text| Row {
                role: "History note".into(),
                text,
            }));
        }
        Ok(())
    }

    pub(crate) async fn conversation_page(
        self: &Arc<Self>,
        p: arco_proto::conversation::PageRequest,
    ) -> Result<Page> {
        self.check_thread_visible(&p.thread_id)?;
        let (id, first, last, prefixes) = self
            .ledger(move |db| {
                let (id, first, last) = db
                    .query_row(
                        "SELECT s.thread, s.first, s.last
                      FROM segment s JOIN member m ON m.root=s.root
                      WHERE m.thread=? AND s.seq=?",
                        params![p.thread_id, p.segment],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, u64>(1)?,
                                row.get::<_, Option<u64>>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(internal)?
                    .ok_or_else(|| bad_request("Unknown conversation segment"))?;
                let prefixes = prior_prefixes(db, &id)?;
                Ok((id, first, last, prefixes))
            })
            .await?;
        let (first, last) = self.counted_range(&id, p.segment, (first, last)).await?;
        let before = p.before.unwrap_or(u64::MAX).min(last.unwrap_or(u64::MAX));
        let items = self.thread_page(Self::items_before(&id, before)).await?;
        let (rows, before) = Self::rows_within(items, (first, before), &prefixes, false)?;
        Ok(Page {
            thread_id: id,
            segment: p.segment,
            before,
            rows,
        })
    }

    fn items_before(id: &str, before: u64) -> ThreadItemsParams {
        ThreadItemsParams {
            thread_id: id.to_owned(),
            before,
            limit: Some(PAGE_ROWS as u32),
            snapshot_seq: None,
            defer_terminal_output: Some(true),
            defer_images: None,
        }
    }

    /// The messages of a page that lie in a segment, whole or with an excerpt of each, and where
    /// the page before it ends.
    fn rows_within(
        mut page: ThreadItemsResult,
        (first, before): (u64, u64),
        prefixes: &[crate::conversation::prefix::PrefixProof],
        whole: bool,
    ) -> Result<(Vec<Row>, Option<u64>)> {
        page.items
            .retain(|i| i.ordinal >= first && i.ordinal < before);
        let older = page
            .items
            .first()
            .map(|i| i.ordinal)
            .filter(|n| page.has_more && *n > first);
        let (rows, cut) = Self::page_rows(page.items, prefixes, whole)?;
        Ok((rows, cut.or(older)))
    }

    /// The messages of a page, and the first item that it has if it leaves out some before that.
    fn page_rows(
        items: Vec<arco_proto::Item>,
        prefixes: &[crate::conversation::prefix::PrefixProof],
        whole: bool,
    ) -> Result<(Vec<Row>, Option<u64>)> {
        let (mut rows, mut cut, mut bytes, mut first) = (Vec::new(), None, 0, None);
        let mut parts = Vec::new();
        for item in items.into_iter().rev() {
            let ordinal = item.ordinal;
            Self::append_message(item, prefixes, whole, &mut parts)?;
            bytes += parts.iter().map(|row| row.text.len()).sum::<usize>();
            if whole && !rows.is_empty() && bytes > PAGE_BYTES {
                cut = first;
                break;
            }
            first = Some(ordinal);
            rows.extend(parts.drain(..).rev());
        }
        rows.reverse();
        Ok((rows, cut))
    }

    fn append_message(
        item: arco_proto::Item,
        prefixes: &[crate::conversation::prefix::PrefixProof],
        whole: bool,
        rows: &mut Vec<arco_proto::conversation::Row>,
    ) -> Result<()> {
        let excerpt = |text: &str| text.chars().take(EXCERPT).collect::<String>();
        let display = |text: String| {
            if whole || text.capacity() <= EXCERPT {
                text
            } else {
                excerpt(&text)
            }
        };
        match item.kind {
            ItemKind::UserMessage { content, .. } => {
                for (index, block) in content.into_iter().enumerate() {
                    if let ContentBlock::Text { mut text } = block {
                        let body = if index == 0
                            && let Some(n) = verified_prefix(
                                &text,
                                prefixes,
                                item.ordinal,
                                &item.id,
                                item.turn_id.as_deref(),
                            )? {
                            let (prefix, body) = if !whole {
                                (excerpt(&text[..n]), excerpt(&text[n..]))
                            } else if n < text.len() - n {
                                // Keep the original allocation with the larger half.
                                let prefix = text[..n].to_owned();
                                text.drain(..n);
                                (prefix, text)
                            } else {
                                let body = text.split_off(n);
                                (text, body)
                            };
                            rows.push(Row {
                                role: "Handoff".into(),
                                text: prefix,
                            });
                            body
                        } else {
                            display(text)
                        };
                        if !body.is_empty() {
                            rows.push(Row {
                                role: "User".into(),
                                text: body,
                            });
                        }
                    }
                }
            }
            ItemKind::AgentMessage { text, .. } => rows.push(Row {
                role: "Assistant".into(),
                text: display(text),
            }),
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(ordinal: u64, text: String) -> arco_proto::Item {
        arco_proto::Item {
            id: format!("answer-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text,
                streaming: false,
            },
        }
    }

    #[test]
    fn the_timeline_has_whole_messages_and_pages_by_their_size() {
        let long = "长".repeat(EXCERPT * 3);
        let owned = long.clone();
        let storage = owned.as_ptr();
        let (rows, cut) = Core::page_rows(vec![answer(1, owned)], &[], true).unwrap();
        assert_eq!((rows[0].text.as_str(), cut), (long.as_str(), None));
        assert_eq!(rows[0].text.as_ptr(), storage);
        let (rows, _) = Core::page_rows(vec![answer(1, long)], &[], false).unwrap();
        assert_eq!(rows[0].text.chars().count(), EXCERPT);

        let half = |ordinal| answer(ordinal, "a".repeat(PAGE_BYTES / 2));
        let (rows, cut) = Core::page_rows((1..=5).map(half).collect(), &[], true).unwrap();
        assert_eq!(
            (rows.len(), cut),
            (2, Some(4)),
            "the next page ends before item 4"
        );
        let huge = answer(2, "b".repeat(PAGE_BYTES * 2));
        let (rows, cut) = Core::page_rows(vec![half(1), huge], &[], true).unwrap();
        assert_eq!((rows.len(), cut), (1, Some(2)));
        assert_eq!(rows[0].text.len(), PAGE_BYTES * 2);
    }

    #[test]
    fn merged_handoff_keeps_block_order_and_bounded_excerpts() {
        let prefix = "交接🙂\n";
        let body = "长".repeat(PAGE_BYTES);
        let proofs = [crate::conversation::prefix::PrefixProof {
            ordinal: 2,
            item: None,
            turn: None,
            bytes: prefix.len(),
            hash: crate::conversation::digest(prefix).unwrap(),
        }];
        let second = "  next\r\n".to_owned();
        let storage = second.as_ptr();
        let item = arco_proto::Item {
            id: "prompt".into(),
            ordinal: 2,
            ts: None,
            turn_id: None,
            kind: ItemKind::user(vec![
                ContentBlock::Text {
                    text: format!("{prefix}{body}"),
                },
                ContentBlock::Text { text: second },
            ]),
        };
        let (short, _) = Core::page_rows(vec![item.clone()], &proofs, false).unwrap();
        assert_eq!(short[1].text, "长".repeat(EXCERPT));
        assert!(short[1].text.capacity() < PAGE_BYTES);
        let items = vec![answer(1, "earlier".into()), item];
        let (rows, cut) = Core::page_rows(items, &proofs, true).unwrap();
        assert_eq!((rows.len(), cut), (3, Some(2)));
        assert_eq!(rows[0].text, prefix);
        assert!(rows[0].text.capacity() < PAGE_BYTES);
        assert_eq!(rows[1].text, body);
        assert_eq!(rows[2].text.as_ptr(), storage);
    }
}
