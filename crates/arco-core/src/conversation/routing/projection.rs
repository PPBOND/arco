use super::*;

struct HistoryInput {
    review: SourceReview,
    earlier_sources: Vec<EarlierSource>,
    labels: Vec<String>,
    target: Target,
    allowance: u64,
    available: u64,
    source_account: Option<String>,
    transfer: Transfer,
}

/// How many earlier members are read at the same time. All readers of histories share two places.
const EARLIER_READS: usize = 2;

/// Waits for all of them, a few at a time. The results keep the order of the members.
async fn read_together<T>(reads: Vec<impl Future<Output = T>>) -> Vec<T> {
    use futures_util::StreamExt;
    let reads = futures_util::stream::iter(reads);
    reads.buffered(EARLIER_READS).collect().await
}

/// An earlier member, or why its history cannot go along.
type Earlier<T> = std::result::Result<T, &'static str>;

fn verify_earlier(
    db: &rusqlite::Connection,
    id: &str,
    sample: ThreadOpenResult,
    profile: Option<&str>,
) -> Result<Earlier<EarlierSource>> {
    if !same_source(db, id, &source_scope(&sample.thread, profile)?)? {
        return Ok(Err("Earlier profile changed or unverified"));
    }
    let cold = sample.items.is_empty();
    let saved = if cold {
        scoped_history(db, &sample.thread, profile)?
    } else {
        None
    };
    let prefixes = prior_prefixes(db, id)?;
    if cold && saved.is_none() {
        return Ok(Err("Earlier source unavailable"));
    }
    Ok(Ok((sample, prefixes, saved)))
}

impl Core {
    async fn earlier_sources(
        self: &Arc<Self>,
        r: &Route,
        source: &ThreadOpenResult,
        omissions: &mut Vec<String>,
    ) -> Result<Vec<EarlierSource>> {
        if r.earlier.is_empty() {
            return Ok(Vec::new());
        }
        let reads = r.earlier.iter();
        let reads: Vec<_> = reads.map(|id| self.handoff_sample(id, 32, false)).collect();
        let samples = read_together(reads).await;
        let samples = r.earlier.iter().cloned().zip(samples);
        let samples = samples.map(|(id, sample)| {
            let Ok(sample) = sample else {
                return Err("Earlier source unavailable");
            };
            if sample.thread.cwd != source.thread.cwd {
                return Err("Different workspace");
            }
            // Not every agent names its account. What counts is that nothing about it changed since
            // the conversation left it.
            let profile = self.target_account(&sample.thread.agent_id).flatten();
            Ok((id, sample, profile))
        });
        let samples: Vec<Earlier<_>> = samples.collect();
        // The ledger has one place for everybody, so all of them are checked in one turn.
        let verified = self
            .ledger(move |db| {
                let samples = samples.into_iter().map(|sample| match sample {
                    Ok((id, sample, profile)) => {
                        verify_earlier(db, &id, sample, profile.as_deref())
                    }
                    Err(reason) => Ok(Err(reason)),
                });
                samples.collect::<Result<Vec<_>>>()
            })
            .await?;
        let mut earlier_sources = Vec::with_capacity(verified.len());
        for earlier in verified {
            match earlier {
                Ok(earlier) => earlier_sources.push(earlier),
                Err(reason) => omissions.push(reason.into()),
            }
        }
        Ok(earlier_sources)
    }

    pub(super) async fn project_route(
        self: &Arc<Self>,
        intent: &Intent,
        mut state: RouteState,
        review: SourceReview,
        mut transfer: Transfer,
        allowance: u64,
        available: u64,
    ) -> Result<(RouteState, Transfer)> {
        let earlier_sources = if intent.current_source_only {
            Vec::new()
        } else {
            self.earlier_sources(&state.route, &state.source, &mut transfer.omissions)
                .await?
        };
        let source = &state.source;
        let account = |sample: &ThreadOpenResult| {
            self.target_account(&sample.thread.agent_id)
                .flatten()
                .unwrap_or_else(|| "profile unknown".to_owned())
        };
        let labels = std::iter::once(source)
            .chain(earlier_sources.iter().map(|(s, _, _)| s))
            .map(account)
            .collect::<Vec<_>>();
        let input = HistoryInput {
            review,
            earlier_sources,
            labels,
            target: intent.target.clone(),
            allowance,
            available,
            source_account: self.target_account(&source.thread.agent_id).flatten(),
            transfer,
        };
        let (returned, hit) = tokio::task::spawn_blocking(move || input.project(state))
            .await
            .map_err(internal)??;
        state = returned;
        let transfer = if intent.approval.is_none() {
            let transfer = Transfer {
                sections: hit.sections.clone(),
                omissions: hit.omissions.clone(),
                permissions: hit.access.clone(),
            };
            *self.ledger_store.preview.lock().unwrap() = Some(hit);
            transfer
        } else {
            state.route.projection = hit.projection;
            Transfer {
                sections: hit.sections,
                omissions: hit.omissions,
                permissions: hit.access,
            }
        };
        Ok((state, transfer))
    }
}

impl HistoryInput {
    fn key(&self, state: &RouteState) -> Result<String> {
        let source = &state.source;
        let mut coverage = state.route.delivered.iter().collect::<Vec<_>>();
        coverage.sort_unstable();
        digest((
            (
                &source.thread,
                &source.options,
                &source.usage,
                source.seq,
                self.review.pages,
                &state.prefixes,
                self.review.origin.as_ref().map(|o| o.revision),
                self.review
                    .origin
                    .is_none()
                    .then_some((&source.items, source.has_more)),
            ),
            &self.earlier_sources,
            &self.labels,
            &self.target,
            state.route.revision,
            self.available,
            &coverage,
            &self.transfer.permissions,
            &self.transfer.omissions,
        ))
    }

    fn project(mut self, state: RouteState) -> Result<(RouteState, HandoffCache)> {
        let key = self.key(&state)?;
        let candidate = self.review.candidate.take();
        let reuse = self.review.reuse;
        if let Some(hit) = candidate.filter(|c| c.key == key && c.created.elapsed().as_secs() <= 90)
        {
            return Ok::<_, AgentError>((state, hit));
        }
        if reuse.is_some() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        let projection = prepare_history(&state.source, self.source_account.as_deref())?;
        let history = self.history(&state)?;
        let mut omissions = self.transfer.omissions;
        let source = &state.source;
        let delivered = &state.route.delivered;
        let mut sections = select_history(history, self.available, &mut omissions);
        // An approved excerpt covers that exact representation only. Check it
        // after shortening too, without advancing coverage over the omitted text.
        if !delivered.is_empty() {
            let mut missing = Vec::with_capacity(sections.len());
            for section in sections {
                if !delivered.contains(&anchor(source, &section)?) {
                    missing.push(section);
                }
            }
            sections = missing;
        }
        omissions.sort();
        omissions.dedup();
        Ok((
            state,
            HandoffCache {
                key,
                origin: self.review.origin,
                allowance: self.allowance,
                projection,
                created: std::time::Instant::now(),
                sections,
                omissions,
                access: self.transfer.permissions,
            },
        ))
    }

    fn history(&mut self, state: &RouteState) -> Result<Vec<Section>> {
        let source = &state.source;
        let earlier_sources = &mut self.earlier_sources;
        let delivered = &state.route.delivered;
        let labels = &self.labels;
        let permissions = &mut self.transfer.permissions;
        let omissions = &mut self.transfer.omissions;
        for (sample, prefixes, _) in earlier_sources.iter_mut() {
            strip_prior_handoffs(prefixes, sample)?;
        }
        let mut history = Vec::new();
        let samples =
            std::iter::once(source).chain(earlier_sources.iter().map(|(sample, _, _)| sample));
        for (member_rank, (sample, label)) in samples.zip(labels).enumerate() {
            let retained = member_rank
                .checked_sub(1)
                .and_then(|i| earlier_sources[i].2.as_ref());
            let (mut items, excluded) = if let Some((rows, notes)) = retained {
                let mut missing = Vec::new();
                for row in rows {
                    let key = anchor(sample, row)?;
                    if !delivered.contains(&key) && !delivered.contains(&format!("excerpt/{key}")) {
                        missing.push(row.clone());
                    }
                }
                omissions.push("Saved member history".into());
                (missing, notes.clone())
            } else {
                extract(sample, 1024 * 1024, delivered)?
            };
            if !items.is_empty() && sample.thread.id != source.thread.id {
                permissions.push(format!(
                    "Earlier source · {} · {}",
                    sample.thread.agent_id, label
                ));
            }
            for item in &mut items {
                item.member_rank = member_rank;
                item.source = format!("{} · {}", item.source, label);
            }
            history.extend(items);
            omissions.extend(excluded);
        }
        Ok(history)
    }
}

/// Each pair can only end together, so this waits forever where one read follows the other.
#[tokio::test]
async fn earlier_members_are_read_two_at_a_time_and_keep_their_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pair = &tokio::sync::Barrier::new(EARLIER_READS);
    let (running, most) = (&AtomicUsize::new(0), &AtomicUsize::new(0));
    let read = |member: usize| async move {
        let now = running.fetch_add(1, Ordering::Relaxed) + 1;
        most.fetch_max(now, Ordering::Relaxed);
        pair.wait().await;
        // The first of a pair ends last.
        for _ in member % 2..2 {
            tokio::task::yield_now().await;
        }
        running.fetch_sub(1, Ordering::Relaxed);
        member
    };
    // No more than four members are ever asked for.
    let reads = read_together((0..4).map(read).collect());
    let limit = std::time::Duration::from_secs(5);
    let members = tokio::time::timeout(limit, reads).await.unwrap();
    assert_eq!(members, [0, 1, 2, 3]);
    assert_eq!(most.load(Ordering::Relaxed), EARLIER_READS);
}
