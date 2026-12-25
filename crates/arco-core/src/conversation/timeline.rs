use super::{
    AgentError, Arc, BTreeMap, ContentBlock, Core, ErrorCode, ItemKind, OptionalExtension, Page,
    Result, Row, bad_request, internal, params, prior_prefixes, scoped_history, verified_prefix,
};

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
        let Some(segment) = self
            .previous_segment(p.thread_id.clone(), p.segment)
            .await?
        else {
            return Ok(None);
        };
        if p.revision.is_some_and(|v| v != segment.revision) {
            return Err(AgentError::new(ErrorCode::Busy, "Timeline changed"));
        }
        let page = self.history_segment(&segment, p).await?;
        let Segment {
            root,
            revision,
            first,
            seq,
            model,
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
                 EXISTS(SELECT 1 FROM segment e WHERE e.root=r.root AND e.seq<s.seq)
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
        use arco_proto::conversation::PageRequest;
        let id = &segment.id;
        let seq = segment.seq;
        let mut page = Page {
            thread_id: id.clone(),
            segment: seq,
            before: None,
            rows: Vec::new(),
        };
        if !self.thread_deleted(id) {
            if self.sessions.get(id).is_none()
                && !id
                    .split_once(':')
                    .is_some_and(|(agent, _)| crate::history::is_codex(agent))
            {
                self.fill_scoped_history(
                    &mut page,
                    id,
                    segment.start,
                    segment.end.min(p.before.unwrap_or(u64::MAX)),
                )
                .await?;
            } else {
                page = self
                    .conversation_page(PageRequest {
                        thread_id: p.thread_id,
                        segment: seq,
                        before: p.before,
                    })
                    .await?;
                page.rows.retain(|r| r.role != "Handoff");
            }
        }
        Ok(page)
    }

    async fn fill_scoped_history(
        self: &Arc<Self>,
        page: &mut Page,
        id: &str,
        start: u64,
        end: u64,
    ) -> Result<()> {
        let summary = self.handoff_sample(id, 0, false).await?.thread;
        let account = self.target_account(&summary.agent_id).flatten();
        let history = self
            .ledger(move |db| scoped_history(db, &summary, account.as_deref()))
            .await?;
        if let Some((mut rows, notes)) = history {
            rows.retain(|s| s.ordinal >= start && s.ordinal < end);
            rows.sort_by_key(|s| (s.ordinal, s.occurrence));
            if rows.len() > 48 {
                let cutoff = rows[rows.len() - 48].ordinal;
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
            for text in notes {
                page.rows.push(Row {
                    role: "History note".into(),
                    text,
                });
            }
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
        let before = p.before.unwrap_or(u64::MAX).min(last.unwrap_or(u64::MAX));
        let mut page = self
            .thread_page(arco_proto::rpc::ThreadItemsParams {
                thread_id: id.clone(),
                before,
                limit: Some(48),
                snapshot_seq: None,
                defer_terminal_output: Some(true),
                defer_images: None,
            })
            .await?;
        page.items
            .retain(|i| i.ordinal >= first && i.ordinal < before);
        let older = page
            .items
            .first()
            .map(|i| i.ordinal)
            .filter(|n| page.has_more && *n > first);
        let mut rows = Vec::new();
        for item in page.items {
            Self::append_message(item, &prefixes, &mut rows)?;
        }
        Ok(Page {
            thread_id: id,
            segment: p.segment,
            before: older,
            rows,
        })
    }

    fn append_message(
        item: arco_proto::Item,
        prefixes: &[crate::conversation::prefix::PrefixProof],
        rows: &mut Vec<arco_proto::conversation::Row>,
    ) -> Result<()> {
        match item.kind {
            ItemKind::UserMessage { content, .. } => {
                for (index, block) in content.into_iter().enumerate() {
                    if let ContentBlock::Text { text } = block {
                        let mut body = text.as_str();
                        if index == 0
                            && let Some(n) = verified_prefix(
                                &text,
                                prefixes,
                                item.ordinal,
                                &item.id,
                                item.turn_id.as_deref(),
                            )?
                        {
                            rows.push(Row {
                                role: "Handoff".into(),
                                text: text[..n].chars().take(4096).collect(),
                            });
                            body = &text[n..];
                        }
                        if !body.is_empty() {
                            rows.push(Row {
                                role: "User".into(),
                                text: body.chars().take(4096).collect(),
                            });
                        }
                    }
                }
            }
            ItemKind::AgentMessage { text, .. } => rows.push(Row {
                role: "Assistant".into(),
                text: text.chars().take(4096).collect(),
            }),
            _ => {}
        }
        Ok(())
    }
}
