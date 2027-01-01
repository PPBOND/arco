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
            owner,
            ..
        } = *menu;
        // Enter was pressed on the previous frame's list. A reply can reorder it before drawing.
        let accepted = state
            .accept
            .then(|| state.choices.swap_remove(state.active));
        state.choices.clear();
        state.calls_off = false;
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
        if matches!(state.tab, 0 | 3) {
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
        }
        if !trigger.command && matches!(state.tab, 0 | 2) {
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
        }
        if !trigger.command && matches!(state.tab, 0 | 1) && state.calls != Calls::Never {
            let agents = self.agent_choices(&owner.agent, &trigger.query);
            if state.calls == Calls::Allowed {
                state.choices.extend(agents);
            } else {
                // Only for someone who looks for an agent.
                let sought = !trigger.query.is_empty() && !agents.is_empty();
                state.calls_off = state.tab == 1 || state.tab == 0 && sought;
            }
        }
        if state.workflows && matches!(state.tab, 0 | 4 | TEAM_TAB) {
            let directory =
                !trigger.command && !self.selected.is_empty() && !self.product.new_thread_open;
            if directory {
                state.teams.suggest(
                    &self.product.workflows,
                    &owner.cwd,
                    &trigger.query,
                    state.tab == TEAM_TAB,
                    &mut state.choices,
                );
            }
            if state.tab != TEAM_TAB && (trigger.command || !trigger.query.is_empty()) {
                self.template_choices(&mut state.choices, trigger, directory);
            }
        }
        order_choices(state, trigger, accepted);
    }

    fn template_choices(&self, choices: &mut Vec<Choice>, trigger: &Trigger, directory: bool) {
        let query = trigger.query.as_str();
        let all = teams::workflow_match(query);
        let teams = !directory && teams::team_match(query);
        for template in &self.product.workflows.templates {
            if template.profile_only() || directory && template.team.is_some() {
                continue;
            }
            if all
                || teams && template.team.is_some()
                || template.name.to_lowercase().contains(query)
            {
                let prefix = if trigger.command { '/' } else { '@' };
                choices.push(Choice {
                    label: format!("{prefix}{}", template.name),
                    detail: if let Some(team) = &template.team {
                        format!(
                            "{} · {}",
                            assets::t("team.hub"),
                            assets::t("team.roles")
                                .replace("{n}", &team.specialists.len().to_string())
                        )
                    } else {
                        template
                            .steps
                            .iter()
                            .take(3)
                            .map(|step| step.title.as_str())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    },
                    insert: String::new(),
                    kind: Entry::Workflow(template.id.clone()),
                });
            }
        }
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
}
fn order_choices(state: &mut State, trigger: &Trigger, accepted: Option<Choice>) {
    let tab = state.tab;
    if tab != 0 {
        state.choices.retain(|c| c.kind.tab() == tab);
    }
    state.choices.sort_by_key(|c| {
        let exact = c
            .label
            .trim_start_matches(['@', '/'])
            .eq_ignore_ascii_case(&trigger.query);
        let group = match c.kind {
            Entry::Team(..) if trigger.query.is_empty() => 0,
            Entry::Agent(_) => 1,
            Entry::Skill => 2,
            Entry::Command => 3,
            Entry::Team(..) => 4,
            Entry::File(_) | Entry::Workflow(_) => 5,
        };
        (!exact, group)
    });
    state.headings = if tab == 0
        && state.teams.available()
        && state
            .choices
            .iter()
            .any(|c| matches!(c.kind, Entry::Team(..)))
    {
        1 + state
            .choices
            .windows(2)
            .filter(|pair| pair[0].kind.tab() != pair[1].kind.tab())
            .count()
    } else {
        0
    };
    state.active = state.active.min(state.choices.len().saturating_sub(1));
    if let Some(previous) = accepted {
        let same = |c: &Choice| c.kind == previous.kind && c.insert == previous.insert;
        if let Some(index) = state.choices.iter().position(same) {
            state.active = index;
        } else {
            state.accept = false;
        }
    }
    state.dirty = false;
}

#[test]
fn enter_keeps_the_displayed_choice_when_a_reply_reorders_the_list() {
    let file = Choice {
        label: "Codex".into(),
        insert: "@Codex ".into(),
        detail: String::new(),
        kind: Entry::File("Codex".into()),
    };
    let agent = Choice {
        kind: Entry::Agent("codex".into()),
        ..file.clone()
    };
    let trigger = trigger("@co", 3).unwrap();
    let mut state = State {
        accept: true,
        choices: vec![file.clone(), agent],
        ..Default::default()
    };
    order_choices(&mut state, &trigger, Some(file.clone()));
    assert!(state.accept && state.active == 1);
    state.choices.pop();
    order_choices(&mut state, &trigger, Some(file));
    assert!(!state.accept);
}
