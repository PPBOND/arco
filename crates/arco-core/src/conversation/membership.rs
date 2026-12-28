use super::{CacheKey, ConfigCategory, Connection, Core, Target};
use crate::home::State;
use arco_proto::{ConfigChoice, ConfigOption, conversation::ModelTarget};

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

/// Whether the model can be set up as the target asks. `settings` are the options that came with
/// the model, or none while they are only known for another one.
fn allows(target: &Target, mode: Option<&ConfigOption>, settings: Option<&[ConfigOption]>) -> bool {
    target.permission_mode.as_ref().is_none_or(|value| {
        mode.is_some_and(|mode| mode.choices.iter().any(|choice| &choice.value == value))
    }) && target.inference.iter().all(|(id, value)| {
        id != &target.option_id
            && settings.into_iter().flatten().any(|o| {
                &o.id == id && inference_option(o) && o.choices.iter().any(|c| &c.value == value)
            })
    })
}

/// What an agent offered in one workspace, as it is in the cache.
struct Catalogue<'a> {
    agent_id: String,
    account: Option<String>,
    version: String,
    /// Read without a choice of the user, so its current model is the agent's own.
    unchosen: bool,
    options: &'a [ConfigOption],
}

impl Catalogue<'_> {
    fn mode(&self) -> Option<&ConfigOption> {
        if self.agent_id != "dario" {
            return None;
        }
        let mut options = self.options.iter();
        options.find(|o| o.category == ConfigCategory::Mode && o.id == "mode")
    }

    fn offers(&self) -> impl Iterator<Item = Offer<'_>> {
        let models = self.options.iter();
        let models = models.filter(|o| o.category == ConfigCategory::Model);
        models.flat_map(move |option| {
            let choices = option.choices.iter();
            let safe = choices.filter(|choice| !choice.danger && !choice.value.is_empty());
            safe.map(move |choice| Offer {
                catalogue: self,
                option,
                choice,
            })
        })
    }
}

/// A model in a catalogue. It borrows everything, because most of them are only compared.
struct Offer<'a> {
    catalogue: &'a Catalogue<'a>,
    option: &'a ConfigOption,
    choice: &'a ConfigChoice,
}

impl Offer<'_> {
    fn model(&self) -> (&str, &str, &str) {
        (
            &self.catalogue.agent_id,
            &self.option.id,
            &self.choice.value,
        )
    }

    fn current(&self) -> bool {
        self.option.current_value == self.choice.value
    }

    fn active(&self) -> bool {
        self.current() && self.catalogue.unchosen
    }

    /// Several catalogues can offer the same model. The lowest rank counts, and the first of those.
    fn rank(&self) -> (bool, bool) {
        (!self.active(), !self.current())
    }

    /// Only the current model of a catalogue has its settings there.
    fn settings(&self) -> Option<&[ConfigOption]> {
        self.current().then_some(self.catalogue.options)
    }

    /// Compares the same as `Target::same_model`, without a copy of the row.
    fn accepts(&self, target: &Target) -> bool {
        let Catalogue {
            account, version, ..
        } = self.catalogue;
        let model = (
            target.agent_id.as_str(),
            target.option_id.as_str(),
            target.model.as_str(),
        );
        self.model() == model
            && account == &target.account
            && version == &target.version
            && self.choice.name == target.label
            && allows(target, self.catalogue.mode(), self.settings())
    }

    fn row(&self) -> ModelTarget {
        #[cfg(test)]
        ROWS_MADE.set(ROWS_MADE.get() + 1);
        let Self {
            catalogue,
            option,
            choice,
        } = self;
        let settings = |options: &[ConfigOption]| {
            let options = options.iter().filter(|o| inference_option(o));
            options.cloned().collect()
        };
        ModelTarget {
            access_mode: catalogue.mode().cloned(),
            description: choice.description.clone().or_else(|| choice.group.clone()),
            active: self.active(),
            settings: self.settings().map(settings),
            target: Target {
                inference: Default::default(),
                permission_mode: None,
                agent_id: catalogue.agent_id.clone(),
                account: catalogue.account.clone(),
                option_id: option.id.clone(),
                model: choice.value.clone(),
                label: choice.name.clone(),
                version: catalogue.version.clone(),
            },
        }
    }
}

#[cfg(test)]
thread_local! {
    static ROWS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many rows for the menu this thread has built. A check of one target needs none.
#[cfg(test)]
pub(crate) fn rows_made() -> usize {
    ROWS_MADE.get()
}

#[cfg(test)]
fn accepts(row: &ModelTarget, target: &Target) -> bool {
    row.target.same_model(target)
        && allows(target, row.access_mode.as_ref(), row.settings.as_deref())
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
    /// The catalogues that count in this workspace, of one agent or of all: the agent is on and
    /// ready, and still has the version that they were read from.
    fn catalogues<'a>(
        &'a self,
        state: &'a State,
        cwd: &'a str,
        only: Option<&'a str>,
    ) -> impl Iterator<Item = Catalogue<'a>> {
        let settings = self.home.settings_snapshot();
        let scratch = self.home.root().join("scratch");
        let workspace = std::path::Path::new(cwd);
        state.options.iter().filter_map(move |(key, entry)| {
            let Ok((agent_id, Some(version), path, selected)) =
                serde_json::from_str::<CacheKey>(key)
            else {
                return None;
            };
            if only.is_some_and(|only| agent_id != only)
                || settings
                    .agents
                    .get(&agent_id)
                    .is_some_and(|config| !config.enabled || config.removed)
                || path.as_deref().map(std::path::Path::new)
                    != Some(Self::option_scope(&agent_id, workspace, &scratch))
                || self.detected_options_version(&agent_id).as_ref() != Some(&version)
            {
                return None;
            }
            Some(Catalogue {
                account: self.target_account(&agent_id)?,
                agent_id,
                version,
                unchosen: selected.is_empty(),
                options: &entry.options,
            })
        })
    }

    /// Whether `targets` has a row for this target. Runs for the preview, the submission and the
    /// admission of every switch, so it looks at the one model and builds no rows.
    pub(crate) fn valid_target(&self, cwd: &str, target: &Target) -> bool {
        self.home.read_state(|state| {
            let agent = Some(target.agent_id.as_str());
            let catalogues: Vec<_> = self.catalogues(state, cwd, agent).collect();
            // The label is no part of this: a row with another one still comes first.
            let same = catalogues
                .iter()
                .flat_map(|catalogue| catalogue.offers())
                .filter(|o| o.option.id == target.option_id && o.choice.value == target.model);
            same.min_by_key(|offer| offer.rank())
                .is_some_and(|offer| offer.accepts(target))
        })
    }

    pub(crate) fn targets(&self, cwd: &str) -> Vec<ModelTarget> {
        self.home.read_state(|state| {
            let catalogues: Vec<_> = self.catalogues(state, cwd, None).collect();
            let mut offers: Vec<_> = catalogues
                .iter()
                .flat_map(|catalogue| catalogue.offers())
                .collect();
            offers.sort_by(|a, b| (a.model(), a.rank()).cmp(&(b.model(), b.rank())));
            offers.dedup_by(|a, b| a.model() == b.model());
            offers.iter().map(|offer| offer.row()).collect()
        })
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
        let saved = self.home.change_state(|state| {
            for (key, target, release) in changes {
                if release {
                    state.provisional.remove(&key);
                } else if let Some(v) = state.provisional.get_mut(&key) {
                    v.1 = target;
                }
            }
        });
        if let Err(error) = saved {
            self.home
                .log(&format!("Could not save reconciled switches: {error}"));
        }
    }
}
