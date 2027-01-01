//! Teams have a run history. Individual specialist mentions use the normal child directory.
use super::*;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    rc::Rc,
};

const CARD_LIMIT: usize = 20;

fn card_status(status: WorkflowRunStatus) -> (u8, &'static str) {
    match status {
        WorkflowRunStatus::NeedsAttention => (0, "workflow.status.needs_attention"),
        WorkflowRunStatus::Running => (1, "workflow.status.running"),
        WorkflowRunStatus::Done => (2, "workflow.status.done"),
        WorkflowRunStatus::Stopped => (2, "workflow.status.stopped"),
    }
}

pub(super) fn send_button(
    ui: &mut Ui<'_>,
    run: &WorkflowRun,
    connected: bool,
    acts: &mut Vec<Act>,
) {
    let Some(team) = run.team.as_ref().filter(|t| t.origin_thread_id.is_some()) else {
        return;
    };
    if run.status != WorkflowRunStatus::Done
        || !run
            .steps
            .iter()
            .any(|s| s.result.as_ref().is_some_and(|s| !s.trim().is_empty()))
    {
        return;
    }
    if let Some(sent) = team.result_sent {
        ui.text(assets::t(if sent {
            "team.sent"
        } else {
            "team.checkOrigin"
        }))
        .text_size(12.)
        .muted()
        .truncate();
    } else if ui
        .button(assets::t("team.sendResult"))
        .small()
        .disabled(!connected)
        .clicked()
    {
        acts.push(Act::Rpc("workflows.sendResult", json!({"runId":run.id})));
    }
}

impl Conversation {
    pub(crate) fn team_cards(&mut self, ui: &mut Ui<'_>, inset: f32, room: f32) -> f32 {
        if self.selected.is_empty()
            || self.product.new_thread_open
            || self.workflows_open()
            || self.guided_child()
        {
            return 0.;
        }
        self.load_origin(false);
        let state = &self.product.workflows;
        let failed = state
            .origins
            .entries
            .get(&self.selected)
            .is_some_and(|page| page.load == Load::Failed);
        let catalogue = &self.product.catalogue;
        // Agent-initiated children already have a tool card at their call site.
        // A user mention has no call ID. Give it a live card in its own parent.
        let mut mentions = catalogue
            .delegated
            .get(&self.selected)
            .into_iter()
            .flatten()
            .rev()
            .filter_map(|id| self.catalog.get(*catalogue.ids.get(id)?))
            .filter(|child| {
                !child.archived
                    && child.parent.as_ref().is_some_and(|p| {
                        p.delegated && p.call_id.is_none() && p.thread_id == self.selected
                    })
            })
            .take(CARD_LIMIT)
            .peekable();
        let mut visible = state
            .by_origin
            .get(&self.selected)
            .into_iter()
            .flatten()
            .rev()
            .filter_map(|id| state.runs.get(id))
            .filter(|r| !r.archived)
            .take(CARD_LIMIT)
            .peekable();
        if !failed && visible.peek().is_none() && mentions.peek().is_none() {
            return 0.;
        }
        let compact = room < 84.;
        let mut retry = false;
        let mut preview = None;
        let mut open_document = None;
        let theme = ui.theme();
        ui.column().w_fill().px(inset).pb(5).children(|ui| {
            ui.scroll().w_fill().max_h(room).children(|ui| {
                if failed {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(assets::t("team.hub")).w_fill().truncate().muted();
                        retry = ui
                            .button(assets::t("common.retry"))
                            .small()
                            .disabled(!self.product.connected)
                            .clicked();
                    });
                }
                if compact {
                    // A single pass over each index. Put the most urgent task first
                    // without allocating, sorting or parsing reports in this narrow strip.
                    let teams = visible.map(|run| {
                        (
                            card_status(run.status),
                            run.template.name.as_str(),
                            &run.id,
                            true,
                        )
                    });
                    let children = mentions.map(|child| {
                        use arco_proto::ThreadStatus;
                        let status = match child.status {
                            ThreadStatus::Running => (1, "status.running"),
                            ThreadStatus::AwaitingInput => (0, "status.awaiting_input"),
                            ThreadStatus::Error => (0, "status.error"),
                            ThreadStatus::Idle => (2, "notify.finished"),
                        };
                        (status, child.title.as_str(), &child.id, false)
                    });
                    let mut rows = [None; 2 * CARD_LIMIT];
                    let mut best = (u8::MAX, 0);
                    let mut count = 0;
                    for (index, row) in teams.chain(children).enumerate() {
                        best = best.min((row.0.0, index));
                        rows[index] = Some(row);
                        count += 1;
                    }
                    if best.1 > 0 {
                        rows[..=best.1].rotate_right(1);
                    }
                    for ((_, status), title, id, team) in rows[..count].iter().flatten().copied() {
                        ui.key((team, id), |ui| {
                            if ui
                                .action_row(title, None, |ui, r| {
                                    ui.row()
                                        .w_fill()
                                        .h(30)
                                        .px(8)
                                        .gap(6)
                                        .items_center()
                                        .rounded(8)
                                        .bg(if r.hovered() {
                                            theme.surface
                                        } else {
                                            theme.background
                                        })
                                        .children(|ui| {
                                            ui.text(title).w_fill().text_size(12.).truncate();
                                            ui.text(assets::t(status)).text_size(12.).muted();
                                        });
                                })
                                .clicked()
                            {
                                preview = Some(if team {
                                    preview::Target::Team(id.clone())
                                } else {
                                    preview::Target::Child(id.clone())
                                });
                            }
                        });
                    }
                    return;
                }
                for child in mentions {
                    ui.key(("mention", &child.id), |ui| {
                        use arco_proto::ThreadStatus;
                        let (status, ink) = match child.status {
                            ThreadStatus::Running => ("status.running", theme.accent),
                            ThreadStatus::AwaitingInput => ("status.awaiting_input", theme.warning),
                            ThreadStatus::Error => ("status.error", theme.danger),
                            ThreadStatus::Idle => ("notify.finished", theme.success),
                        };
                        let label = format!("{} · {}", child.title, assets::t("team.openSession"));
                        if ui
                            .action_row(&label, None, |ui, r| {
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .rounded(12)
                                    .border(
                                        1,
                                        if r.hovered() {
                                            theme.accent
                                        } else {
                                            theme.border
                                        },
                                    )
                                    .bg(theme.surface)
                                    .px(10)
                                    .py(7)
                                    .gap(8)
                                    .children(|ui| {
                                        canvas::sized_mark(
                                            ui,
                                            Some(arco_proto::harness_of(&child.agent_id)),
                                            19.,
                                        );
                                        ui.column().w_fill().gap(2).children(|ui| {
                                            ui.text(&child.title)
                                                .font_semibold()
                                                .text_size(13.)
                                                .w_fill()
                                                .truncate();
                                            if let Some(preview) = child
                                                .preview
                                                .as_deref()
                                                .and_then(|s| s.lines().next())
                                                .filter(|s| !s.is_empty() && *s != child.title)
                                            {
                                                ui.text(preview)
                                                    .text_size(12.)
                                                    .muted()
                                                    .w_fill()
                                                    .truncate();
                                            }
                                        });
                                        ui.text(assets::t(status)).text_color(ink).text_size(12.);
                                        ui.image(&assets::icon_color_at(
                                            ui,
                                            "chevron-right",
                                            false,
                                            theme.muted_foreground,
                                            14.,
                                        ))
                                        .size(14, 14);
                                    });
                            })
                            .clicked()
                        {
                            preview = Some(preview::Target::Child(child.id.clone()));
                        }
                    });
                }
                for run in visible {
                    ui.key(("team-card", &run.id), |ui| {
                        let summary =
                            ui.local(("deliverable", run.updated_at), || Rc::new(delivery(run)));
                        ui.column()
                            .w_fill()
                            .gap(1)
                            .rounded(12)
                            .border(1, theme.border)
                            .bg(theme.surface)
                            .children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .px(10)
                                    .gap(8)
                                    .children(|ui| {
                                        ui.image(&assets::icon_color_at(
                                            ui,
                                            "layers",
                                            false,
                                            theme.accent,
                                            17.,
                                        ))
                                        .size(17, 17);
                                        if ui
                                            .action_row(&run.template.name, None, |ui, _| {
                                                ui.column().w_fill().py(7).gap(3).children(|ui| {
                                                    ui.row()
                                                        .w_fill()
                                                        .gap(8)
                                                        .items_center()
                                                        .children(|ui| {
                                                            ui.text(&run.template.name)
                                                                .w_fill()
                                                                .font_semibold()
                                                                .truncate()
                                                                .text_size(13.);
                                                            let (_, label) =
                                                                card_status(run.status);
                                                            ui.text(format_args!(
                                                                "{} · {}/{}",
                                                                assets::t(label),
                                                                summary.done,
                                                                run.steps.len()
                                                            ))
                                                            .text_size(11.)
                                                            .muted();
                                                        });
                                                    if summary.lines.is_empty() {
                                                        let task =
                                                            run.task.as_deref().unwrap_or_default();
                                                        ui.text(
                                                            task.lines().next().unwrap_or_default(),
                                                        )
                                                        .w_fill()
                                                        .text_size(12.)
                                                        .muted()
                                                        .truncate();
                                                    }
                                                    for line in &summary.lines {
                                                        ui.text(line)
                                                            .w_fill()
                                                            .text_size(12.)
                                                            .muted()
                                                            .truncate();
                                                    }
                                                });
                                            })
                                            .clicked()
                                        {
                                            preview = Some(preview::Target::Team(run.id.clone()));
                                        }
                                        if run.team.as_ref().and_then(|t| t.result_sent)
                                            == Some(true)
                                        {
                                            ui.text(assets::t("team.sent"))
                                                .text_size(11.)
                                                .muted()
                                                .truncate();
                                        }
                                        if assets::button(
                                            ui,
                                            "chevron-right",
                                            assets::t("workflow.templates"),
                                        ) {
                                            preview = Some(preview::Target::Team(run.id.clone()));
                                        }
                                    });
                                if !summary.links.is_empty() {
                                    ui.row().w_fill().pl(28).gap(4).children(|ui| {
                                        let direct =
                                            if ui.available_width() < 480. { 1 } else { 2 };
                                        for (name, href) in summary.links.iter().take(direct) {
                                            let icon = assets::icon_color_at(
                                                ui,
                                                "file-text",
                                                false,
                                                theme.accent,
                                                13.,
                                            );
                                            if ui.key(href, |ui| {
                                                ui.button(name)
                                                    .small()
                                                    .ghost()
                                                    .icon(&icon)
                                                    .tooltip(href.as_ref())
                                                    .clicked()
                                            }) {
                                                open_document =
                                                    Some((href.to_string(), run.cwd.clone()));
                                            }
                                        }
                                        if summary.links.len() > direct {
                                            let more = format!("+{}", summary.links.len() - direct);
                                            let trigger =
                                                ui.button(&more).small().ghost().response();
                                            ui.dropdown_menu(&trigger)
                                                .side(cpui::Side::Top)
                                                .children(|ui| {
                                                    for (_, href) in &summary.links[direct..] {
                                                        if ui.menu_item(href.as_ref()).clicked() {
                                                            open_document = Some((
                                                                href.to_string(),
                                                                run.cwd.clone(),
                                                            ));
                                                        }
                                                    }
                                                });
                                        }
                                    });
                                }
                            });
                    });
                }
            });
        });
        if retry {
            self.load_origin(true);
        }
        if let Some((link, cwd)) = open_document {
            self.open_link_at(&link, cwd);
        }
        if let Some(target) = preview {
            self.show_task_preview(ui, target);
        }
        room + 5.
    }
}

pub(super) fn team_tree(
    ui: &mut Ui<'_>,
    room: f32,
    runs: &BTreeMap<String, RunSnapshot>,
    templates: &[WorkflowTemplate],
    cache: &mut Option<Vec<(String, Vec<(String, usize)>)>>,
    folded: &mut BTreeSet<String>,
    open: Option<&str>,
    expanded: Option<&str>,
    hover: cpui::Color,
    acts: &mut Vec<Act>,
) {
    let groups = cache.get_or_insert_with(|| {
        let mut map = BTreeMap::<String, Vec<(String, usize)>>::new();
        for run in runs.values().filter(|r| r.team.is_some() && !r.archived) {
            map.entry(run.template.id.clone())
                .or_default()
                .push((run.id.clone(), completed(run)));
        }
        let sort = |id: &String| {
            let r = &runs[id];
            (
                matches!(
                    r.status,
                    WorkflowRunStatus::Done | WorkflowRunStatus::Stopped
                ),
                std::cmp::Reverse(r.updated_at),
            )
        };
        let mut groups: Vec<_> = map.into_iter().collect();
        for (_, ids) in &mut groups {
            ids.sort_by_key(|(id, _)| sort(id));
        }
        groups.sort_by_key(|(_, ids)| sort(&ids[0].0));
        groups
    });
    if groups.is_empty() {
        return;
    }
    let theme = ui.theme();
    ui.scroll().w_fill().max_h(room).children(|ui| {
        for (key, ids) in groups.iter() {
            let name = templates
                .iter()
                .find(|t| &t.id == key)
                .map_or(&runs[&ids[0].0].template.name, |t| &t.name);
            let closed = folded.contains(key);
            ui.key(("team-folder", key), |ui| {
                if ui
                    .action_row(name, None, |ui, r| {
                        ui.row()
                            .w_fill()
                            .h(27)
                            .items_center()
                            .pl(14)
                            .pr(9)
                            .gap(7)
                            .rounded(6)
                            .bg(if r.hovered() { hover } else { hover.alpha(0.) })
                            .children(|ui| {
                                ui.image(&assets::icon_color_at(
                                    ui,
                                    if closed {
                                        "chevron-right"
                                    } else {
                                        "chevron-down"
                                    },
                                    false,
                                    theme.muted_foreground,
                                    13.,
                                ))
                                .size(13, 13);
                                ui.text(name)
                                    .font_medium()
                                    .text_size(13.)
                                    .w_fill()
                                    .truncate();
                                ui.text(ids.len().to_string()).muted().text_size(11.);
                            });
                    })
                    .clicked()
                    && !folded.remove(key)
                {
                    folded.insert(key.clone());
                }
                if !closed {
                    for (id, done) in ids {
                        let run = &runs[id];
                        ui.key(id, |ui| {
                            ui.column().pl(12).w_fill().children(|ui| {
                                run_row(
                                    ui,
                                    run,
                                    open == Some(id.as_str()),
                                    hover,
                                    Some((*done, expanded == Some(id.as_str()))),
                                    acts,
                                );
                            });
                        });
                    }
                }
            });
        }
    });
}

// Positions refer only to the current saved template snapshot. The owning
// state discards this index on every replacement, save and deletion.
pub(super) type SpecialistGroups = Vec<(Option<String>, Vec<(usize, usize)>)>;

fn specialist_groups(templates: &[WorkflowTemplate]) -> SpecialistGroups {
    let mut groups = BTreeMap::<Option<&str>, Vec<_>>::new();
    let mut seen = HashSet::new();
    let indexed = templates.iter().enumerate();
    for (owner, template) in indexed
        .clone()
        .filter(|(_, t)| t.profile_only())
        .chain(indexed.filter(|(_, t)| !t.profile_only()))
    {
        let Some(team) = &template.team else { continue };
        for (index, step) in team.specialists.iter().enumerate() {
            if seen.insert(team.specialist_key(template, &step.id)) {
                let kind = team
                    .specialist_types
                    .as_ref()
                    .and_then(|m| m.get(&step.id))
                    .map(String::as_str);
                groups.entry(kind).or_default().push((owner, index));
            }
        }
    }
    groups
        .into_iter()
        .map(|(kind, roles)| (kind.map(str::to_owned), roles))
        .collect()
}

pub(super) fn specialists(
    ui: &mut Ui<'_>,
    room: f32,
    templates: &[WorkflowTemplate],
    cache: &mut Option<SpecialistGroups>,
    open: &mut bool,
    folded: &mut BTreeSet<String>,
    selected: Option<(&str, &str)>,
    hover: cpui::Color,
    acts: &mut Vec<Act>,
) {
    let theme = ui.theme();
    let label = assets::t("team.role.specialist");
    ui.row()
        .w_fill()
        .h(34)
        .items_center()
        .gap(2)
        .children(|ui| {
            if ui
                .action_row(label, Some(selected.is_some()), |ui, r| {
                    ui.row()
                        .w_fill()
                        .h(32)
                        .px(grid::PAD)
                        .gap(grid::PAD)
                        .items_center()
                        .rounded(crate::sidebar::ROUND)
                        .bg(if r.hovered() { hover } else { hover.alpha(0.) })
                        .children(|ui| {
                            ui.image(&assets::icon_color_at(
                                ui,
                                "bot",
                                false,
                                theme.muted_foreground,
                                16.,
                            ))
                            .size(16, 16);
                            ui.text(label).text_size(13.5).truncate().w_fill();
                            ui.image(&assets::icon_color_at(
                                ui,
                                if *open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                false,
                                theme.muted_foreground,
                                13.,
                            ))
                            .size(13, 13);
                        });
                })
                .clicked()
            {
                *open = !*open;
            }
            let plus = assets::icon_color_at(ui, "plus", false, theme.muted_foreground, 16.);
            let trigger = ui
                .button(assets::t("team.addSpecialist"))
                .icon(&plus)
                .icon_only()
                .small()
                .ghost()
                .tooltip(assets::t("team.addSpecialist"))
                .response();
            if trigger.clicked() {
                *open = true;
                acts.push(Act::NewSpecialist);
            }
        });
    if !*open {
        return;
    }
    let groups = cache.get_or_insert_with(|| specialist_groups(templates));
    if groups.is_empty() {
        if ui
            .button(assets::t("team.addSpecialist"))
            .ghost()
            .small()
            .clicked()
        {
            acts.push(Act::NewSpecialist);
        }
        return;
    }
    ui.key("specialists", |ui| {
        ui.scroll().w_fill().max_h(room).children(|ui| {
            for (kind, roles) in groups.iter() {
                let kind = kind
                    .as_deref()
                    .unwrap_or_else(|| assets::t("team.uncategorized"));
                let closed = folded.contains(kind);
                if ui.key(kind, |ui| {
                    ui.action_row(kind, None, |ui, r| {
                        ui.row()
                            .w_fill()
                            .h(26)
                            .items_center()
                            .pl(14)
                            .pr(9)
                            .gap(7)
                            .rounded(6)
                            .bg(if r.hovered() { hover } else { hover.alpha(0.) })
                            .children(|ui| {
                                ui.image(&assets::icon_color_at(
                                    ui,
                                    if closed {
                                        "chevron-right"
                                    } else {
                                        "chevron-down"
                                    },
                                    false,
                                    theme.muted_foreground,
                                    13.,
                                ))
                                .size(13, 13);
                                ui.text(kind)
                                    .text_size(12.)
                                    .font_medium()
                                    .truncate()
                                    .w_fill();
                                ui.text(roles.len().to_string()).muted().text_size(11.);
                            });
                    })
                    .clicked()
                }) && !folded.remove(kind)
                {
                    folded.insert(kind.into());
                }
                if closed {
                    continue;
                }
                for &(owner, index) in roles {
                    let template = &templates[owner];
                    let Some(team) = &template.team else { continue };
                    let step = &team.specialists[index];
                    let alias = team
                        .specialist_aliases
                        .as_ref()
                        .and_then(|m| m.get(&step.id));
                    let on = selected == Some((template.id.as_str(), step.id.as_str()));
                    ui.key(("specialist", &template.id, &step.id), |ui| {
                        let response = ui.action_row(&step.title, Some(on), |ui, r| {
                            let row = ui
                                .row()
                                .w_fill()
                                .h(30)
                                .pl(32)
                                .pr(8)
                                .gap(7)
                                .items_center()
                                .rounded(crate::sidebar::ROUND);
                            let row = if on {
                                crate::sidebar::open_row(row, &theme)
                            } else {
                                row.bg(if r.hovered() { hover } else { hover.alpha(0.) })
                            };
                            row.children(|ui| {
                                canvas::sized_mark(
                                    ui,
                                    step.agent_id.as_deref().map(arco_proto::harness_of),
                                    16.,
                                );
                                ui.text(&step.title).text_size(12.5).truncate().w_fill();
                                if let Some(alias) = alias {
                                    ui.row().max_w(78).children(|ui| {
                                        ui.text(format_args!("@{alias}"))
                                            .text_size(11.)
                                            .muted()
                                            .truncate();
                                    });
                                }
                            });
                        });
                        ui.tooltip(&response, &format!("{} · {}", template.name, step.title));
                        if response.clicked() && !on {
                            acts.push(Act::EditSpecialist(
                                template.id.clone(),
                                Some(step.id.clone()),
                            ));
                        }
                    });
                }
            }
        })
    });
}

#[derive(Default)]
struct Delivery {
    done: usize,
    lines: Vec<String>,
    links: Vec<(String, Rc<str>)>,
}

/// Read the result preview once for the card. Only explicit Markdown links and
/// document paths are actionable. The full report stays on the run.
fn delivery(run: &WorkflowRun) -> Delivery {
    let mut result = Delivery {
        done: completed(run),
        ..Delivery::default()
    };
    if run.team.is_none() || run.status != WorkflowRunStatus::Done {
        return result;
    }
    let steps = run.delivery_steps();
    let mut seen = HashSet::new();
    if let [step] = steps.as_slice() {
        if let Some(text) = run
            .steps
            .iter()
            .find(|s| s.step_id == step.id)
            .and_then(|s| s.result.as_deref())
        {
            read_report(&mut result, &mut seen, None, text);
        }
    } else if !steps.is_empty() {
        let reports: HashMap<_, _> = run
            .steps
            .iter()
            .filter_map(|s| Some((s.step_id.as_str(), s.result.as_deref()?)))
            .collect();
        for step in steps {
            if let Some(text) = reports.get(step.id.as_str()) {
                read_report(&mut result, &mut seen, Some(&step.title), text);
            }
        }
    }
    result
}

fn read_report(
    result: &mut Delivery,
    seen: &mut HashSet<Rc<str>>,
    title: Option<&str>,
    text: &str,
) {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut line = String::new();
    let mut complete = false;
    let mut heading = false;
    let mut linked = false;
    let mut code = false;
    for event in Parser::new(text) {
        let mut target = None;
        match event {
            Event::Start(Tag::Heading { .. }) => heading = true,
            Event::End(TagEnd::Heading(_)) => heading = false,
            Event::Start(Tag::CodeBlock(_)) => code = true,
            Event::End(TagEnd::CodeBlock) => code = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                linked = true;
                target = Some(dest_url)
            }
            Event::End(TagEnd::Link) => linked = false,
            Event::Text(part) | Event::Code(part) if !code && !heading => {
                if !complete {
                    line.push_str(&part);
                }
                if !linked
                    && part.len() <= 260
                    && part.rsplit_once('.').is_some_and(|(_, ext)| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "md" | "pdf" | "docx" | "html"
                        )
                    })
                    && !part.contains(char::is_whitespace)
                {
                    target = Some(part);
                }
            }
            Event::End(TagEnd::Paragraph) | Event::SoftBreak | Event::HardBreak
                if !complete && !line.trim().is_empty() =>
            {
                complete = true;
            }
            _ => {}
        }
        if let Some(href) = target
            && !href.chars().any(char::is_control)
            && (href.starts_with("https://")
                || href.starts_with("http://")
                || crate::document::local_file(&href).is_some())
            && !seen.contains(href.as_ref())
        {
            let name = href
                .rsplit(['/', '\\'])
                .find(|s| !s.is_empty())
                .unwrap_or(&href);
            let mut short = name.chars().take(22).collect::<String>();
            if short.len() < name.len() {
                short.push('…');
            }
            let href = Rc::<str>::from(href.as_ref());
            seen.insert(href.clone());
            result.links.push((short, href));
        }
    }
    let line = line.trim();
    if !line.is_empty() {
        result.lines.push(match title {
            Some(title) => format!("{title} · {line}"),
            None => line.to_owned(),
        });
    }
}

#[test]
fn delivery_card_follows_custom_endpoints_and_human_approval() {
    let mut run = super::tests::team_run_fixture("run", "origin");
    let step = |id: &str, kind: &str, next: &[&str]| -> WorkflowStep {
        serde_json::from_value(
            json!({"id":id, "title":id, "kind":kind, "prompt":"fixture", "next":next}),
        )
        .unwrap()
    };
    let report = |id: &str, text: &str| -> WorkflowStepState {
        serde_json::from_value(json!({"stepId":id, "status":"done", "rounds":1,
            "sentBack":0, "sendBackUsed":0, "feedback":[], "result":text}))
        .unwrap()
    };
    // C was inserted between A and B and appended to the stored array.
    run.template.steps = vec![
        step("A", "agent", &["C", "D"]),
        step("B", "agent", &["approval"]),
        step("approval", "human", &[]),
        step("D", "agent", &[]),
        step("C", "agent", &["B"]),
    ];
    run.steps = vec![
        report(
            "D",
            "Second report\n\n[shared](docs/shared.md) [more](docs/d.pdf)",
        ),
        report("C", "Intermediate\n\n[skip](docs/c.md)"),
        report("A", "Start"),
        report("approval", "Approved"),
        report(
            "B",
            "First report\n\n[one](docs/b.md) [shared](docs/shared.md)",
        ),
    ];
    let card = delivery(&run);
    assert_eq!(card.lines, ["B · First report", "D · Second report"]);
    assert_eq!(
        card.links
            .iter()
            .map(|(_, path)| path.as_ref())
            .collect::<Vec<_>>(),
        ["docs/b.md", "docs/shared.md", "docs/d.pdf"]
    );
    run.status = WorkflowRunStatus::Running;
    assert!(delivery(&run).links.is_empty());
}
