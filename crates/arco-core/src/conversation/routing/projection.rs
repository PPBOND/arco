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

impl Core {
    async fn earlier_sources(
        self: &Arc<Self>,
        r: &Route,
        source: &ThreadOpenResult,
        omissions: &mut Vec<String>,
    ) -> Result<Vec<EarlierSource>> {
        let mut earlier_sources = Vec::new();
        for previous in &r.earlier {
            let Ok(earlier) = self.handoff_sample(previous, 32, false).await else {
                omissions.push("Earlier source unavailable".into());
                continue;
            };
            if earlier.thread.cwd != source.thread.cwd {
                omissions.push("Different workspace".into());
                continue;
            }
            let key = previous.clone();
            let summary = earlier.thread.clone();
            let cold = earlier.items.is_empty();
            let profile = self
                .target_account(&summary.agent_id)
                .flatten()
                .filter(|s| !s.is_empty());
            if profile.is_none() {
                omissions.push("Earlier profile unavailable".into());
                continue;
            }
            let verified = self
                .ledger(move |db| {
                    if !same_source(db, &key, &source_scope(&summary, profile.as_deref())?)? {
                        return Ok(None);
                    }
                    let saved = if cold {
                        scoped_history(db, &summary, profile.as_deref())?
                    } else {
                        None
                    };
                    Ok(Some((prior_prefixes(db, &key)?, saved)))
                })
                .await?;
            let Some((prefixes, saved)) = verified else {
                omissions.push("Earlier profile changed or unverified".into());
                continue;
            };
            if cold && saved.is_none() {
                omissions.push("Earlier source unavailable".into());
                continue;
            }
            earlier_sources.push((earlier, prefixes, saved));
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
