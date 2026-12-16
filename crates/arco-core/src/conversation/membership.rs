use super::{CacheKey, ConfigCategory, Connection, Core, Target, ThreadSummary};

impl Core {
    pub(crate) fn targets(&self, cwd: &str) -> Vec<Target> {
        let mut targets = Vec::new();
        let settings = self.home.settings_snapshot();
        self.home.read_state(|state| {
            for (key, entry) in &state.options {
                let Ok((agent_id, Some(version), path, _)) = serde_json::from_str::<CacheKey>(key)
                else {
                    continue;
                };
                if settings
                    .agents
                    .get(&agent_id)
                    .is_some_and(|config| !config.enabled)
                    || path.as_deref() != Some(cwd)
                    || self.detected_options_version(&agent_id).as_ref() != Some(&version)
                {
                    continue;
                }
                let Some(account) = self.target_account(&agent_id) else {
                    continue;
                };
                for option in &entry.options {
                    if option.category != ConfigCategory::Model {
                        continue;
                    }
                    for choice in &option.choices {
                        if !choice.danger && !choice.value.is_empty() {
                            targets.push(Target {
                                agent_id: agent_id.clone(),
                                account: account.clone(),
                                option_id: option.id.clone(),
                                model: choice.value.clone(),
                                label: choice.name.clone(),
                                version: version.clone(),
                            });
                        }
                    }
                }
            }
        });
        targets.sort_by(|a, b| {
            (&a.agent_id, &a.option_id, &a.model).cmp(&(&b.agent_id, &b.option_id, &b.model))
        });
        targets.dedup_by(|a, b| {
            a.agent_id == b.agent_id && a.model == b.model && a.option_id == b.option_id
        });
        targets
    }

    pub(crate) fn private_candidate(&self, id: &str) -> bool {
        self.home.read_state(|state| {
            state
                .provisional
                .values()
                .any(|(agent, target)| match target {
                    Some(exact) => id == exact,
                    None => id
                        .strip_prefix(agent)
                        .is_some_and(|tail| tail.starts_with(':')),
                })
        })
    }

    pub(crate) fn private_summary(&self, thread: &ThreadSummary) -> bool {
        self.private_candidate(&thread.id)
            || thread
                .parent
                .as_ref()
                .is_some_and(|parent| self.private_candidate(&parent.thread_id))
    }

    pub(super) fn reconcile_candidates(&self, db: &Connection) {
        let changes = self.home.read_state(|state| {
            state.provisional.iter().filter_map(|(key, (_, old))| {
                let (target,phase,checked): (Option<String>,String,bool) = db.query_row(
                    "SELECT target,phase,EXISTS(SELECT 1 FROM evidence e WHERE e.seq=o.seq AND checked=1)
                     FROM operation o WHERE receipt=?",
                    [key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).ok()?;
                let release = matches!(phase.as_str(),"confirmed"|"settled") || checked
                    || target.is_none() && matches!(phase.as_str(),"cancelled"|"rejected");
                (release || target.is_some() && old != &target).then(||(key.clone(),target,release))
            }).collect::<Vec<_>>()
        });
        if changes.is_empty() {
            return;
        }
        let released: Vec<_> = changes
            .iter()
            .filter_map(|(_, target, release)| if *release { target.clone() } else { None })
            .collect();
        if self
            .home
            .change_state(|state| {
                for (key, target, release) in changes {
                    if release {
                        state.provisional.remove(&key);
                    } else if let Some(v) = state.provisional.get_mut(&key) {
                        v.1 = target;
                    }
                }
            })
            .is_ok()
        {
            // Neither transition invalidates unrelated sessions or the current
            // navigation generation. Re-advertise only an authorized candidate.
            for id in released {
                if !self.private_candidate(&id)
                    && !self.thread_deleted(&id)
                    && let Ok(Some(thread)) = self.store.get_catalog(&id)
                {
                    self.publish_thread_change(self.overlay_with_live(thread));
                }
            }
        } else {
            self.home
                .log("Candidate visibility remains restricted until reconciliation");
        }
    }
}
