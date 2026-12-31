//! Per-launch controls. Only the selected strategy travels with a run.
use crate::assets;
use arco_proto::rpc::{TeamPolicy, TeamReview, TeamRoute, WorkflowTeamMode};
use cpui::Ui;

#[derive(Default)]
pub(super) struct Strategy {
    pub(super) efforts: std::collections::BTreeMap<String, String>,
    pub route: TeamRoute,
    pub(super) review: TeamReview,
    limit: Option<u32>,
    topics: String,
    command: String,
    briefs: String,
    advanced: bool,
    pub(super) confirmed: Option<String>,
}

impl Strategy {
    pub(super) fn clear_execution(&mut self) {
        self.efforts.clear();
        self.command.clear();
        self.briefs.clear();
        self.confirmed = None;
    }
    pub fn current(&self, mode: WorkflowTeamMode) -> Option<TeamPolicy> {
        let mut policy = TeamPolicy {
            efforts: (!self.efforts.is_empty()).then(|| self.efforts.clone()),
            route: self.route,
            ..Default::default()
        };
        if mode == WorkflowTeamMode::Implementation {
            policy.review = self.review.clone();
            if !self.command.trim().is_empty() {
                policy.check = Some(self.command.trim().into());
            }
            if self.route == TeamRoute::Direct && !self.briefs.trim().is_empty() {
                policy.writers = Some(
                    self.briefs
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect(),
                );
            }
            if self.review != TeamReview::Once {
                policy.max_revisions = self.limit;
            }
        }
        (policy != TeamPolicy::default()).then_some(policy)
    }

    pub fn hint(&self, implementation: bool) -> &'static str {
        match self.route {
            TeamRoute::Consult => "team.hintConsult",
            TeamRoute::ParallelReview => "team.hintParallel",
            TeamRoute::Delegate => "team.hintDelegate",
            TeamRoute::Direct => "team.hintDirect",
            TeamRoute::Adaptive if implementation => "team.routeImplementation",
            TeamRoute::Adaptive => "team.routeAnalysis",
        }
    }

    pub fn controls(
        &mut self,
        ui: &mut Ui<'_>,
        implementation: bool,
        limit: u32,
        last: Option<&TeamPolicy>,
        pending: bool,
    ) {
        let mut routes = vec![
            (TeamRoute::Adaptive, "team.adaptive"),
            (TeamRoute::Delegate, "team.delegate"),
        ];
        if implementation {
            routes.push((TeamRoute::Direct, "team.direct"));
        } else {
            routes.extend([
                (TeamRoute::Consult, "team.consult"),
                (TeamRoute::ParallelReview, "team.parallel_review"),
            ]);
        }
        if !routes.iter().any(|(r, _)| *r == self.route) {
            self.route = TeamRoute::Adaptive;
        }
        ui.row()
            .w_fill()
            .gap(6)
            .items_center()
            .disabled(pending)
            .children(|ui| {
                let choices: Vec<_> = routes.iter().map(|(_, k)| (*k, assets::t(k))).collect();
                let mut chosen = routes.iter().find(|(r, _)| *r == self.route).unwrap().1;
                if ui
                    .select(&mut chosen, &choices)
                    .aria_label(assets::t("team.collab"))
                    .small()
                    .w_fill()
                    .changed()
                {
                    self.route = routes.iter().find(|(_, k)| *k == chosen).unwrap().0;
                }
                if implementation {
                    let mut review = match self.review {
                        TeamReview::UntilPass => "team.until_pass",
                        TeamReview::Once => "team.once",
                        TeamReview::Fixed(_) => "team.fixed",
                        TeamReview::Dimensions(_) => "team.dimensions",
                        TeamReview::ByDiff => "team.by_diff",
                    };
                    let choices = [
                        "team.until_pass",
                        "team.once",
                        "team.fixed",
                        "team.dimensions",
                        "team.by_diff",
                    ]
                    .map(|k| (k, assets::t(k)));
                    if ui
                        .select(&mut review, &choices)
                        .aria_label(assets::t("team.reviewPolicy"))
                        .small()
                        .w_fill()
                        .changed()
                    {
                        self.review = match review {
                            "team.once" => TeamReview::Once,
                            "team.fixed" => TeamReview::Fixed(3),
                            "team.dimensions" => TeamReview::Dimensions(Vec::new()),
                            "team.by_diff" => TeamReview::ByDiff,
                            _ => TeamReview::UntilPass,
                        };
                    }
                }
                if implementation {
                    let label = if self.route == TeamRoute::Direct {
                        "team.parallelOptions"
                    } else {
                        "team.command"
                    };
                    if ui
                        .button(format!(
                            "{} {}",
                            if self.advanced { "−" } else { "+" },
                            assets::t("team.advanced")
                        ))
                        .small()
                        .outline()
                        .tooltip(assets::t(label))
                        .clicked()
                    {
                        self.advanced = !self.advanced;
                    }
                }
                if let Some(previous) = last
                    && ui
                        .button(assets::t("team.repeatPolicy"))
                        .small()
                        .ghost()
                        .clicked()
                {
                    self.route = previous.route;
                    self.review = previous.review.clone();
                    self.limit = previous.max_revisions;
                    if let TeamReview::Dimensions(items) = &self.review {
                        self.topics = items.join("\n");
                    }
                }
            });
        if implementation
            && (self.advanced
                || !self.command.is_empty()
                || (self.route == TeamRoute::Direct && !self.briefs.is_empty()))
        {
            ui.column()
                .w_fill()
                .gap(5)
                .disabled(pending)
                .children(|ui| {
                    if self.advanced {
                        ui.text(assets::t("team.command"))
                            .text_size(12.)
                            .muted()
                            .w_fill();
                        ui.text_input(&mut self.command)
                            .w_fill()
                            .aria_label(assets::t("team.command"))
                            .placeholder("cargo test --locked");
                        if self.route == TeamRoute::Direct {
                            ui.text(assets::t("team.integrateHint"))
                                .text_size(12.)
                                .muted()
                                .w_fill();
                            ui.textarea(&mut self.briefs)
                                .w_fill()
                                .multiline(2)
                                .max_rows(3)
                                .placeholder(assets::t("team.briefs"))
                                .aria_label(assets::t("team.briefs"));
                        }
                    } else if !self.command.is_empty()
                        || (self.route == TeamRoute::Direct && !self.briefs.is_empty())
                    {
                        ui.text(format!(
                            "{} {}",
                            self.command,
                            if self.route == TeamRoute::Direct {
                                self.briefs.as_str()
                            } else {
                                ""
                            }
                        ))
                        .text_size(12.)
                        .w_fill()
                        .truncate();
                    }
                });
        }
        if !implementation || self.review == TeamReview::Once {
            return;
        }
        ui.row()
            .w_fill()
            .items_center()
            .gap(6)
            .disabled(pending)
            .children(|ui| {
                if let TeamReview::Fixed(n) = &mut self.review {
                    ui.text(assets::t("team.required"))
                        .text_size(12.)
                        .truncate()
                        .w_fill();
                    ui.number_input(n, 1..=100u32)
                        .aria_label(assets::t("team.required"))
                        .small()
                        .w(76);
                }
                let mut n = self.limit.unwrap_or(limit);
                ui.text(assets::t("team.revisions"))
                    .text_size(12.)
                    .truncate()
                    .w_fill();
                ui.number_input(&mut n, 0..=100u32)
                    .aria_label(assets::t("team.revisions"))
                    .small()
                    .w(76);
                self.limit = (n != limit).then_some(n);
            });
        if let TeamReview::Dimensions(items) = &mut self.review {
            ui.textarea(&mut self.topics)
                .w_fill()
                .multiline(2)
                .max_rows(3)
                .disabled(pending)
                .placeholder(assets::t("team.topics"))
                .aria_label(assets::t("team.topics"));
            *items = self
                .topics
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
        }
    }
}

#[test]
fn execution_options_stay_in_the_confirmed_implementation() {
    let mut s = Strategy {
        route: TeamRoute::Direct,
        briefs: "first\nsecond".into(),
        command: "cargo test".into(),
        confirmed: Some("token".into()),
        ..Default::default()
    };
    let implementation = s.current(WorkflowTeamMode::Implementation).unwrap();
    assert_eq!(implementation.check.as_deref(), Some("cargo test"));
    assert_eq!(implementation.writers.unwrap(), ["first", "second"]);
    s.route = TeamRoute::Adaptive;
    assert!(s.current(WorkflowTeamMode::Analysis).is_none());
    assert!(
        s.current(WorkflowTeamMode::Implementation)
            .unwrap()
            .writers
            .is_none()
    );
    s.clear_execution();
    assert!(s.confirmed.is_none() && s.current(WorkflowTeamMode::Implementation).is_none());
}
