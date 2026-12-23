use super::{CacheKey, ConfigCategory, Connection, Core, Target, ThreadSummary};
use arco_proto::{ConfigOption, conversation::ModelTarget};

pub(super) fn inference_option(o: &ConfigOption) -> bool {
    (o.category == ConfigCategory::ThoughtLevel
        || (o.category == ConfigCategory::Other
            && matches!(
                o.id.as_str(),
                "speed" | "serviceTier" | "ultracode" | "fast"
            )))
        && !o.choices.is_empty()
        && o.choices.iter().all(|c| !c.danger)
}

fn accepts(row: &ModelTarget, target: &Target) -> bool {
    row.target.same_model(target)
        && target.permission_mode.as_ref().is_none_or(|value| {
            row.access_mode
                .as_ref()
                .is_some_and(|mode| mode.choices.iter().any(|choice| &choice.value == value))
        })
        && target.inference.iter().all(|(id, value)| {
            id != &target.option_id
                && row.settings.iter().flatten().any(|o| {
                    &o.id == id
                        && inference_option(o)
                        && o.choices.iter().any(|c| &c.value == value)
                })
        })
}

#[test]
fn picker_target_binds_safe_choices_to_one_model() {
    let row: ModelTarget = serde_json::from_value(serde_json::json!({
        "agentId":"claude","account":null,"optionId":"model","model":"fable","label":"Fable","version":"fixture",
        "settings":[{"id":"effort","name":"Effort","category":"thought_level","currentValue":"high","choices":[{"value":"high","name":"High"}]},
                    {"id":"mode","name":"Mode","category":"mode","currentValue":"plan","choices":[{"value":"plan","name":"Plan"}]}]
    })).unwrap();
    let mut target = row.target.clone();
    assert!(accepts(&row, &target));
    target.inference.insert("effort".into(), "high".into());
    assert!(accepts(&row, &target));
    target.inference.insert("mode".into(), "plan".into());
    assert!(!accepts(&row, &target));
    target.inference.remove("mode");
    target.inference.insert("effort".into(), "max".into());
    assert!(!accepts(&row, &target));
    target.inference.clear();
    target.model = "opus".into();
    assert!(!accepts(&row, &target));
}

impl Core {
    pub(super) fn valid_target(&self, cwd: &str, target: &Target) -> bool {
        self.targets(cwd).iter().any(|row| accepts(row, target))
    }

    pub(crate) fn targets(&self, cwd: &str) -> Vec<ModelTarget> {
        let mut targets = Vec::new();
        let settings = self.home.settings_snapshot();
        self.home.read_state(|state| {
            for (key, entry) in &state.options {
                let Ok((agent_id, Some(version), path, selected)) =
                    serde_json::from_str::<CacheKey>(key)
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
                let mode = (agent_id == "dario")
                    .then(|| {
                        entry
                            .options
                            .iter()
                            .find(|o| o.category == ConfigCategory::Mode && o.id == "mode")
                    })
                    .flatten();
                for option in &entry.options {
                    if option.category != ConfigCategory::Model {
                        continue;
                    }
                    for choice in &option.choices {
                        if !choice.danger && !choice.value.is_empty() {
                            let current = option.current_value == choice.value;
                            targets.push(ModelTarget {
                                access_mode: mode.cloned(),
                                description: choice
                                    .description
                                    .clone()
                                    .or_else(|| choice.group.clone()),
                                active: current && selected.is_empty(),
                                settings: current.then(|| {
                                    entry
                                        .options
                                        .iter()
                                        .filter(|o| inference_option(o))
                                        .cloned()
                                        .collect()
                                }),
                                target: Target {
                                    inference: Default::default(),
                                    permission_mode: None,
                                    agent_id: agent_id.clone(),
                                    account: account.clone(),
                                    option_id: option.id.clone(),
                                    model: choice.value.clone(),
                                    label: choice.name.clone(),
                                    version: version.clone(),
                                },
                            });
                        }
                    }
                }
            }
        });
        targets.sort_by(|a, b| {
            let (x, y) = (&a.target, &b.target);
            (
                &x.agent_id,
                &x.option_id,
                &x.model,
                !a.active,
                a.settings.is_none(),
            )
                .cmp(&(
                    &y.agent_id,
                    &y.option_id,
                    &y.model,
                    !b.active,
                    b.settings.is_none(),
                ))
        });
        targets.dedup_by(|a, b| {
            let (a, b) = (&a.target, &b.target);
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
