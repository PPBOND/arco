//! Shared specialists change together. Only profile fields travel between
//! roles. Routing, participation, step IDs and past runs belong to the respective team.
use super::*;
use crate::home::Home;

const UPDATES: &str = "template-updates";
const PENDING: &str = "pending";

impl Core {
    pub(super) fn lock_templates(&self) -> Result<std::sync::MutexGuard<'_, ()>> {
        let guard = self.workflows.templates.lock().unwrap();
        if let Some(pending) = store::load::<Vec<WorkflowTemplate>>(&self.home, UPDATES, PENDING)? {
            materialize(&self.home, &pending)?;
        }
        Ok(guard)
    }

    pub(super) fn saved_template(&self, id: &str) -> Result<Option<WorkflowTemplate>> {
        let _guard = self.lock_templates()?;
        store::load(&self.home, store::TEMPLATES, id)
    }
}

fn materialize(home: &Home, updates: &[WorkflowTemplate]) -> Result<()> {
    for t in updates {
        store::save_template(home, t)?;
    }
    store::remove(home, UPDATES, PENDING)
}

pub(super) fn commit(
    home: &Home,
    template: &WorkflowTemplate,
    mut updates: Vec<WorkflowTemplate>,
) -> Result<()> {
    if updates.is_empty() {
        return store::save_template(home, template);
    }
    updates.push(template.clone());
    // This atomic write is the commit point. After interruption the next template
    // operation replays identical versions under the same lock before exposing any.
    store::save(home, UPDATES, PENDING, &updates)?;
    if let Err(error) = materialize(home, &updates) {
        home.log(&format!(
            "Saved specialist updates await recovery: {}",
            error.message
        ));
    }
    Ok(())
}

// A custom step has no directory fields. A roster entry with empty fields
// explicitly clears them when editing an existing link.
#[derive(PartialEq)]
struct Directory<'a> {
    category: Option<&'a String>,
    alias: Option<&'a String>,
}

#[derive(PartialEq)]
struct Profile<'a> {
    title: &'a String,
    prompt: &'a String,
    agent_id: &'a Option<String>,
    options: &'a BTreeMap<String, String>,
    directory: Option<Directory<'a>>,
}

impl<'a> Profile<'a> {
    fn read(template: &'a WorkflowTemplate, id: &str) -> Result<Self> {
        let team = template.team.as_ref().expect("team template");
        let role = team.specialists.iter().find(|s| s.id == id);
        let step = role
            .or_else(|| template.steps.iter().find(|s| s.id == id))
            .ok_or_else(|| bad_request("Missing shared specialist"))?;
        Ok(Self {
            title: &step.title,
            prompt: &step.prompt,
            agent_id: &step.agent_id,
            options: &step.options,
            directory: role.map(|_| Directory {
                category: team.specialist_types.as_ref().and_then(|m| m.get(id)),
                alias: team.specialist_aliases.as_ref().and_then(|m| m.get(id)),
            }),
        })
    }

    fn apply(&self, template: &mut WorkflowTemplate, id: &str) -> Result<()> {
        let team = template.team.as_mut().expect("team template");
        let role = team.specialists.iter_mut().find(|s| s.id == id);
        if role.is_some()
            && let Some(directory) = &self.directory
        {
            for (map, value) in [
                (&mut team.specialist_types, directory.category),
                (&mut team.specialist_aliases, directory.alias),
            ] {
                if let Some(value) = value {
                    map.get_or_insert_default()
                        .insert(id.to_owned(), value.clone());
                } else if let Some(map) = map {
                    map.remove(id);
                }
            }
        }
        let step = role
            .or_else(|| template.steps.iter_mut().find(|s| s.id == id))
            .ok_or_else(|| bad_request("Missing shared specialist"))?;
        step.title.clone_from(self.title);
        step.prompt.clone_from(self.prompt);
        step.agent_id.clone_from(self.agent_id);
        step.options.clone_from(self.options);
        if team.profile_only == Some(true) {
            template.name.clone_from(self.title);
        }
        Ok(())
    }
}

pub(super) fn linked_updates(
    home: &Home,
    template: &mut WorkflowTemplate,
    previous: Option<&WorkflowTemplate>,
) -> Result<Vec<WorkflowTemplate>> {
    let Some(team) = template.team.as_ref() else {
        return Ok(vec![]);
    };
    let prior = previous.and_then(|t| t.team.as_ref());
    if prior.is_some_and(|t| {
        t.custom_coordination == Some(true) && team.custom_coordination.is_none()
            || t.consensus == Some(true) && team.consensus.is_none()
            || t.specialist_links.as_ref().is_some_and(|m| !m.is_empty())
                && team.specialist_links.is_none()
            || t.required_specialists
                .as_ref()
                .is_some_and(|m| !m.is_empty())
                && team.required_specialists.is_none()
            || t.specialist_aliases.as_ref().is_some_and(|m| !m.is_empty())
                && team.specialist_aliases.is_none()
            || t.specialist_types.as_ref().is_some_and(|m| !m.is_empty())
                && team.specialist_types.is_none()
            || t.specialist_modes.as_ref().is_some_and(|m| !m.is_empty())
                && team.specialist_modes.is_none()
    }) {
        return Err(bad_request(
            "Reopen this team in a client that supports specialist settings",
        ));
    }
    let Some(links) = team.specialist_links.as_ref().filter(|m| !m.is_empty()) else {
        return Ok(vec![]);
    };

    // Compare with the saved local revision, even when the last peer detached.
    // A mode, limit or graph-only edit leaves the shared generation unchanged.
    let mut pending = HashMap::new();
    for (id, key) in links {
        let existing = prior
            .and_then(|t| t.specialist_links.as_ref())
            .and_then(|m| m.get(id))
            == Some(key);
        if existing && Profile::read(template, id)? == Profile::read(previous.unwrap(), id)? {
            continue;
        }
        pending.insert(key.clone(), (id.clone(), existing, Vec::new()));
    }
    if pending.is_empty() {
        return Ok(vec![]);
    }

    let mut others: Vec<WorkflowTemplate> = store::load_all(home, store::TEMPLATES)?;
    others.retain(|t| t.id != template.id && t.team.is_some());
    // Resolve every reference against the same snapshot before changing any keys.
    for (index, other) in others.iter().enumerate() {
        let roster = other.team.as_ref().unwrap();
        for step in roster.specialists.iter().chain(&other.steps) {
            if step.kind == WorkflowStepKind::Agent
                && let Some((_, _, peers)) =
                    pending.get_mut(&roster.specialist_key(other, &step.id))
            {
                peers.push((index, step.id.clone()));
            }
        }
    }

    let mut dirty = HashSet::new();
    for (key, (id, existing, peers)) in pending {
        if !existing {
            // A first link reads the current profile. A custom step may have
            // supplied the key in the picker, but only a roster owns directory data.
            let &(index, ref local) = peers
                .iter()
                .find(|(i, local)| {
                    others[*i]
                        .team
                        .as_ref()
                        .unwrap()
                        .specialists
                        .iter()
                        .any(|s| s.id == *local)
                })
                .or_else(|| peers.first())
                .ok_or_else(|| {
                    bad_request(
                        "The shared specialist changed. Reopen the team and choose it again",
                    )
                })?;
            let owner = &mut others[index];
            Profile::read(owner, local)?.apply(template, &id)?;
            let keys = owner
                .team
                .as_mut()
                .unwrap()
                .specialist_links
                .get_or_insert_default();
            if !keys.contains_key(local) {
                keys.insert(local.clone(), key);
                dirty.insert(owner.id.clone());
            }
            continue;
        }

        let fresh = format!(
            "{}{}{}{}",
            random_hex()?,
            random_hex()?,
            random_hex()?,
            random_hex()?
        );
        let source = Profile::read(template, &id)?;
        for (index, local) in peers {
            let other = &mut others[index];
            source.apply(other, &local)?;
            other
                .team
                .as_mut()
                .unwrap()
                .specialist_links
                .get_or_insert_default()
                .insert(local, fresh.clone());
            dirty.insert(other.id.clone());
        }
        template
            .team
            .as_mut()
            .unwrap()
            .specialist_links
            .as_mut()
            .unwrap()
            .insert(id, fresh);
    }
    team::check_team(template)?;
    others.retain(|t| dirty.contains(&t.id));
    for t in &mut others {
        team::check_team(t)?;
        t.updated_at = now().max(t.updated_at.saturating_add(1));
    }
    Ok(others)
}
