use super::*;

impl Conversation {
    pub(super) fn rebuild_choices(
        &self,
        state: &mut State,
        menu: &Suggestions<'_>,
        use_native: bool,
    ) {
        let Suggestions {
            trigger,
            agent_name,
            model_query,
            zh,
            ..
        } = *menu;
        state.choices.clear();
        let mut slash_skills = std::collections::HashSet::new();
        if trigger.command {
            let commands = if use_native {
                &self.product.commands[..]
            } else {
                state.commands.as_deref().unwrap_or_default()
            };
            for target in &state.targets {
                if target.insert.starts_with('/') {
                    slash_skills.insert(target.name.as_str());
                }
            }
            self.command_choices(
                &mut state.choices,
                commands,
                trigger,
                agent_name,
                &mut slash_skills,
            );
        }
        for target in &state.targets {
            if target.insert.starts_with('/')
                && (!trigger.command || !slash_skills.contains(target.name.as_str()))
            {
                continue;
            }
            if trigger.command && crate::side_questions::reserved(&target.name) {
                continue;
            }
            if target.name.to_lowercase().contains(&trigger.query) {
                let prefix = if trigger.command { "/" } else { "@" };
                state.choices.push(Choice {
                    label: format!("{prefix}{}", target.name),
                    detail: target
                        .description
                        .clone()
                        .unwrap_or_else(|| format!("{} · {}", agent_name, target.insert)),
                    insert: format!("{} ", target.insert),
                    kind: Entry::Skill,
                });
            }
        }
        if !trigger.command {
            for path in &state.files {
                if matches(path, &trigger.query) {
                    let (detail, name) =
                        path.rsplit_once(['/', '\\']).unwrap_or(("", path.as_str()));
                    state.choices.push(Choice {
                        label: name.into(),
                        detail: detail.into(),
                        insert: format!("@{path} "),
                        kind: Entry::File(path.clone()),
                    });
                }
            }
            if model_query && let Some(models) = &state.models {
                self.model_choices_for_query(&mut state.choices, models, trigger);
                self.agent_choices(&mut state.choices, models, trigger, state.tab, zh);
            }
        }
        order_choices(state, trigger);
    }
    fn command_choices(
        &self,
        choices: &mut Vec<Choice>,
        commands: &[arco_proto::SlashCommand],
        trigger: &Trigger,
        agent_name: &str,
        slash_skills: &mut std::collections::HashSet<&str>,
    ) {
        let mut seen = std::collections::HashSet::new();
        for cmd in commands {
            let name = cmd.name.trim_start_matches('/');
            if !name.is_empty()
                && !crate::side_questions::reserved(name)
                && name.to_lowercase().contains(&trigger.query)
                && seen.insert(name)
            {
                choices.push(Choice {
                    label: format!("/{name}"),
                    detail: cmd
                        .description
                        .clone()
                        .or_else(|| cmd.input_hint.clone())
                        .unwrap_or_else(|| agent_name.to_owned()),
                    insert: format!("/{name} "),
                    kind: if slash_skills.remove(name) {
                        Entry::Skill
                    } else {
                        Entry::Command
                    },
                });
            }
        }
        if self.builtin_side_question() && "btw".contains(&trigger.query) {
            choices.push(Choice {
                label: "/btw".into(),
                detail: assets::t("side.command").into(),
                insert: "/btw ".into(),
                kind: Entry::Command,
            });
        }
    }
    fn model_choices_for_query(
        &self,
        choices: &mut Vec<Choice>,
        models: &[arco_proto::conversation::ModelTarget],
        trigger: &Trigger,
    ) {
        let agents: std::collections::HashMap<_, _> = self
            .product
            .agents
            .iter()
            .map(|agent| (agent.id.as_str(), agent.name.as_str()))
            .collect();
        let mut counts = std::collections::HashMap::new();
        for target in models.iter().map(|row| &row.target) {
            *counts
                .entry((&target.agent_id, &target.account, &target.label))
                .or_insert(0usize) += 1;
        }
        for target in models.iter().map(|row| &row.target) {
            let name = agents
                .get(target.agent_id.as_str())
                .copied()
                .unwrap_or(&target.agent_id);
            let detail = match &target.account {
                Some(account) => format!("{name} · {account}"),
                None => name.to_owned(),
            };
            let detail = if counts[&(&target.agent_id, &target.account, &target.label)] > 1 {
                format!("{} · {} · {detail}", target.model, target.option_id)
            } else {
                detail
            };
            if trigger.query.is_empty()
                || format!(
                    "{} {} {} {}",
                    target.label, detail, target.model, target.agent_id
                )
                .to_lowercase()
                .contains(&trigger.query)
            {
                choices.push(Choice {
                    label: target.label.clone(),
                    detail,
                    insert: String::new(),
                    kind: Entry::Model(target.clone()),
                });
            }
        }
    }
    fn agent_choices(
        &self,
        choices: &mut Vec<Choice>,
        models: &[arco_proto::conversation::ModelTarget],
        trigger: &Trigger,
        tab: usize,
        zh: bool,
    ) {
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        if tab != 1 && trigger.query.is_empty() {
            return;
        }
        let listed = models
            .iter()
            .map(|m| m.target.agent_id.as_str())
            .collect::<std::collections::HashSet<_>>();
        for a in self.product.usable_agents().filter(|a| {
            a.auth.state != arco_proto::AuthState::Required && !listed.contains(a.id.as_str())
        }) {
            if tab == 1
                || !trigger.query.is_empty()
                    && format!("{} {}", a.name, a.id)
                        .to_lowercase()
                        .contains(&trigger.query)
            {
                choices.push(Choice {
                    label: a.name.clone(),
                    detail: tr("查看该智能体的模型", "Browse models for this agent").into(),
                    insert: String::new(),
                    kind: Entry::Load(a.id.clone()),
                });
            }
        }
    }
}
fn order_choices(state: &mut State, trigger: &Trigger) {
    let tab = state.tab;
    state.choices.retain(|c| tab == 0 || c.kind.tab() == tab);
    state.choices.sort_by_key(|c| {
        let exact = c
            .label
            .trim_start_matches(['@', '/'])
            .eq_ignore_ascii_case(&trigger.query);
        let group = match c.kind {
            Entry::Model(_) => 1,
            Entry::File(_) => 2,
            Entry::Skill => 0,
            Entry::Command => 1,
            Entry::Load(_) => 3,
        };
        (!exact, group)
    });
    state.active = state.active.min(state.choices.len().saturating_sub(1));
    state.dirty = false;
}
