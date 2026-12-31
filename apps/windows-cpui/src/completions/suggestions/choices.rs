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
            if state.calls != Calls::Never {
                let agents = self.agent_choices(&owner.agent, &trigger.query);
                if state.calls == Calls::Allowed {
                    state.choices.extend(agents);
                } else {
                    // Only for someone who looks for an agent.
                    let sought = !trigger.query.is_empty() && !agents.is_empty();
                    state.calls_off = state.tab == 1 || state.tab == 0 && sought;
                }
            } else if state.tab == 1 {
                state.tab = 0;
            }
        }
        if ((!self.selected.is_empty() && !self.guided_child())
            || (self.product.new_thread_open && self.product.new_parent().is_none()))
            && !state.pasted
            && (trigger.command || !trigger.query.is_empty())
        {
            let all = "workflow".starts_with(&trigger.query)
                || assets::t("workflow.templates")
                    .to_lowercase()
                    .contains(&trigger.query);
            for template in &self.product.workflows.templates {
                let team = template.team.as_ref();
                let team_match = team.is_some()
                    && ("team".starts_with(&trigger.query)
                        || assets::t("team.hub")
                            .to_lowercase()
                            .contains(&trigger.query));
                if all || team_match || template.name.to_lowercase().contains(&trigger.query) {
                    state.choices.push(Choice {
                        label: format!(
                            "{}{}",
                            if trigger.command { "/" } else { "@" },
                            template.name
                        ),
                        detail: if let Some(team) = team {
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
        order_choices(state, trigger, accepted);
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
    state.choices.retain(|c| tab == 0 || c.kind.tab() == tab);
    state.choices.sort_by_key(|c| {
        let exact = c
            .label
            .trim_start_matches(['@', '/'])
            .eq_ignore_ascii_case(&trigger.query);
        let group = match c.kind {
            Entry::Agent(_) => 0,
            Entry::Skill => 1,
            Entry::Command => 2,
            Entry::File(_) | Entry::Workflow(_) => 3,
        };
        (!exact, group)
    });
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
