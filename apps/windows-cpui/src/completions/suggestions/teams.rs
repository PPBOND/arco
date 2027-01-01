//! The @ directory is local to one composer. Keep indices only while editing
//! this token. A launch always uses the saved IDs and the normal preview.
use super::*;
use crate::workflows;
use arco_proto::rpc::{WorkflowStep, WorkflowTemplate};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

const PREVIEW: usize = 3;

#[derive(Default)]
pub(in crate::completions) struct Teams {
    picked: Vec<Entry>,
    rows: Option<Vec<Row>>,
}

struct Row {
    template: usize,
    specialist: Option<usize>,
    // A single directory entry may also belong to other teams.
    linked: Vec<usize>,
}

impl Teams {
    pub(super) fn remember(&mut self, entry: &Entry) {
        // Single-specialist launches create children without a saved role ID.
        // Remember explicit picks, never infer identity from a child's title.
        self.picked.retain(|old| old != entry);
        self.picked.insert(0, entry.clone());
        self.picked.truncate(8);
        self.invalidate();
    }

    pub(super) fn invalidate(&mut self) {
        self.rows = None;
    }

    pub(super) fn available(&self) -> bool {
        self.rows.as_ref().is_some_and(|rows| !rows.is_empty())
    }

    pub(super) fn suggest(
        &mut self,
        workflows: &workflows::State,
        cwd: &str,
        query: &str,
        full: bool,
        out: &mut Vec<Choice>,
    ) {
        let rows = self
            .rows
            .get_or_insert_with(|| directory(workflows, cwd, &self.picked));
        let preview = query.is_empty() && !full;
        let teams = team_match(query) || workflow_match(query);
        let specialists = query.is_empty()
            || assets::t("team.role.specialist")
                .to_lowercase()
                .contains(query)
            || query == "specialist";
        let mut related = HashSet::new();
        let mut unmatched = Vec::new();
        let limit = if preview { PREVIEW } else { rows.len() };
        for row in rows.iter().take(limit) {
            let Some(template) = workflows.templates.get(row.template) else {
                continue;
            };
            let Some(team) = &template.team else { continue };
            let Some(index) = row.specialist else {
                if teams || template.name.to_lowercase().contains(query) {
                    out.push(team_choice(template, team.specialists.len()));
                } else if !specialists {
                    unmatched.push((row.template, template, team.specialists.len()));
                }
                continue;
            };
            let Some(role) = team.specialists.get(index) else {
                continue;
            };
            let alias = team
                .specialist_aliases
                .as_ref()
                .and_then(|m| m.get(&role.id))
                .map(String::as_str);
            let category = team
                .specialist_types
                .as_ref()
                .and_then(|m| m.get(&role.id))
                .map_or(assets::t("team.uncategorized"), String::as_str);
            let by_alias = !query.is_empty()
                && !role.title.eq_ignore_ascii_case(query)
                && alias.is_some_and(|a| a.to_lowercase().contains(query));
            if !specialists
                && !by_alias
                && !role.title.to_lowercase().contains(query)
                && !category.to_lowercase().contains(query)
            {
                continue;
            }
            if !teams && !specialists {
                related.insert(row.template);
                related.extend(row.linked.iter().copied());
            }
            let (name, other) = match alias {
                Some(alias) if by_alias => (alias, Some(role.title.as_str())),
                _ => (role.title.as_str(), alias),
            };
            out.push(Choice {
                label: format!("@{name}"),
                detail: specialist_detail(template, role, other, category),
                insert: String::new(),
                kind: Entry::Team(template.id.clone(), Some(role.id.clone())),
            });
        }
        // Team aliases and categories come from their members. Direct hits
        // stay ahead of these teams, including when Enter accepts the first row.
        if !related.is_empty() {
            for (index, template, count) in unmatched {
                if related.contains(&index) {
                    out.push(team_choice(template, count));
                }
            }
        }
    }
}

fn team_choice(template: &WorkflowTemplate, count: usize) -> Choice {
    Choice {
        label: format!("@{}", template.name),
        detail: assets::t("team.roles").replace("{n}", &count.to_string()),
        insert: String::new(),
        kind: Entry::Team(template.id.clone(), None),
    }
}

pub(super) fn workflow_match(query: &str) -> bool {
    "workflow".starts_with(query)
        || assets::t("workflow.templates")
            .to_lowercase()
            .contains(query)
}

pub(super) fn team_match(query: &str) -> bool {
    "team".starts_with(query)
        || assets::t("team.hub").to_lowercase().contains(query)
        || assets::t("team.starter").to_lowercase().contains(query)
}

fn specialist_detail(
    template: &WorkflowTemplate,
    role: &WorkflowStep,
    other: Option<&str>,
    category: &str,
) -> String {
    let model = role
        .options
        .get("model")
        .or_else(|| {
            role.options
                .iter()
                .find(|(key, _)| key.contains("model"))
                .map(|(_, v)| v)
        })
        .or(role.agent_id.as_ref())
        .map(|id| workflows::display_model(id));
    let mut detail = String::new();
    for part in [
        other,
        model.as_deref(),
        Some(template.name.as_str()),
        Some(category),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    {
        if !detail.is_empty() {
            detail.push_str(" · ");
        }
        detail.push_str(part);
    }
    detail
}

fn directory(workflows: &workflows::State, cwd: &str, picked: &[Entry]) -> Vec<Row> {
    if !workflows.templates.iter().any(|t| t.team.is_some()) {
        return Vec::new();
    }
    // Scan loaded runs once per menu, never once per candidate or keystroke.
    let mut used = HashMap::new();
    if !cwd.is_empty() {
        for run in workflows.runs.values() {
            if run.archived || run.cwd != cwd {
                continue;
            }
            let Some(team) = &run.team else { continue };
            let selected = team.selection.iter().flatten().map(|s| Some(s.as_str()));
            for role in std::iter::once(None).chain(selected) {
                let time = used
                    .entry((run.template.id.as_str(), role))
                    .or_insert(run.updated_at);
                *time = (*time).max(run.updated_at);
            }
        }
    }
    let mut rows = Vec::new();
    let mut shared = HashMap::<String, usize>::new();
    for (template, saved) in workflows.templates.iter().enumerate() {
        let Some(team) = &saved.team else { continue };
        let rank = |role: Option<&str>| {
            let target = (saved.id.as_str(), role);
            let pick = picked.iter().position(|e| e.launch() == Some(target));
            (pick.map(Reverse), used.get(&target).copied())
        };
        if !saved.profile_only() {
            rows.push((
                rank(None),
                Row {
                    template,
                    specialist: None,
                    linked: Vec::new(),
                },
            ));
        }
        for (i, role) in team.specialists.iter().enumerate() {
            let row = Row {
                template,
                specialist: Some(i),
                linked: Vec::new(),
            };
            let recent = rank(Some(&role.id));
            let key = team.specialist_key(saved, &role.id);
            if let Some(&index) = shared.get(&key) {
                let (best, source) = &mut rows[index];
                *best = (*best).max(recent);
                // Use the same profile as the sidebar, even if a linked team came first.
                if saved.profile_only() {
                    source.linked.push(source.template);
                    source.template = template;
                    source.specialist = Some(i);
                } else {
                    source.linked.push(template);
                }
            } else {
                shared.insert(key, rows.len());
                rows.push((recent, row));
            }
        }
    }
    rows.sort_by_key(|(rank, _)| Reverse(*rank));
    // Keep both kinds discoverable when one kind fills the whole preview.
    if rows.len() > PREVIEW
        && let Some(other) = rows
            .iter()
            .position(|(_, row)| row.specialist.is_some() != rows[0].1.specialist.is_some())
        && other >= PREVIEW
    {
        rows[PREVIEW - 1..=other].rotate_right(1);
    }
    rows.into_iter().map(|(_, row)| row).collect()
}
