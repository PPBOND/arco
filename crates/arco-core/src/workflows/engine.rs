//! The run state machine. Every change to a run goes through [`Machine`], which edits the
//! run and lists the session actions to perform. It does no I/O, so tests drive it directly.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;

use arco_agent_api::Result;
use arco_proto::rpc::{TEAM_ACCEPTANCE, TEAM_SYNTHESIS, TeamReview, TeamReviewRecord, TeamRoute};
use arco_proto::rpc::{
    TEAM_AUTHOR, TEAM_COORDINATOR, TEAM_REVIEWER, TEAM_VERIFIER, WorkflowAttention,
    WorkflowDecision, WorkflowFeedback, WorkflowRemedy, WorkflowRun, WorkflowRunStatus,
    WorkflowRunTeam, WorkflowSettingDrift, WorkflowStep, WorkflowStepKind, WorkflowStepState,
    WorkflowStepStatus, WorkflowTeamMember, WorkflowTeamRole,
};

use super::{
    reports, team,
    texts::{self, Lang, Verdict},
};
use crate::bad_request;

/// A session action the caller performs after the change is saved.
#[derive(Debug, PartialEq)]
pub(super) enum Effect {
    Start {
        step: String,
        agent: String,
        cwd: String,
        options: BTreeMap<String, String>,
        text: String,
        guard: Option<Guard>,
    },
    Send {
        step: String,
        thread: String,
        text: String,
        guard: Option<Guard>,
    },
}

/// What a team step's session must still be before Arco writes to it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Guard {
    pub agent: String,
    pub account: Option<String>,
    /// The launch confirmed Magpie's unrestricted variant of the shared mode ID.
    pub magpie_full_access: bool,
    /// The agreed settings, after explicit changes in the step's session.
    pub settings: BTreeMap<String, String>,
}

/// A team run keeps this many past send-backs with their reasons.
const SEND_BACK_NOTES: usize = 50;

const PREVIEW_BYTES: usize = reports::PREVIEW;

pub(super) struct Machine<'a> {
    pub(super) run: &'a mut WorkflowRun,
    lang: Lang,
    home: Option<&'a crate::home::Home>,
    pub(super) effects: Vec<Effect>,
    /// The send-back under way was decided by the user.
    manual: bool,
}

use WorkflowStepStatus as S;

impl<'a> Machine<'a> {
    pub(super) fn new(run: &'a mut WorkflowRun, lang: Lang) -> Self {
        Self {
            run,
            lang,
            home: None,
            effects: Vec::new(),
            manual: false,
        }
    }

    pub(super) fn with_reports(mut self, home: &'a crate::home::Home) -> Self {
        self.home = Some(home);
        self
    }

    pub(super) fn begin(&mut self) {
        self.split_reviews();
        for id in start_steps(self.run) {
            self.schedule(&id);
        }
    }

    /// The step's session exists. `awaiting` says that the agent has yet to confirm the task: a
    /// team keeps its text until it does.
    pub(super) fn started(&mut self, step: &str, thread: String, awaiting: bool) {
        let state = self.state(step);
        if state.status != S::Queued {
            return;
        }
        state.thread_id = Some(thread);
        state.status = S::Running;
        self.taken(step, awaiting);
    }

    /// The session took the message. `awaiting` as for [`Self::started`].
    pub(super) fn sent(&mut self, step: &str, awaiting: bool) {
        if self.state(step).status == S::Queued {
            self.state(step).status = S::Running;
            self.taken(step, awaiting);
        }
    }

    fn taken(&mut self, step: &str, awaiting: bool) {
        match &mut self.run.team {
            Some(team) if awaiting => {
                if !team.queued.iter().any(|s| s == step) {
                    team.queued.push(step.into());
                }
            }
            _ => self.state(step).pending_message = None,
        }
    }

    /// A start that returned after the step was stopped. The agent has the task when it says so,
    /// so Continue goes on in that session without the task or a confirmation of non-delivery.
    pub(super) fn started_late(&mut self, step: &str, thread: String, awaiting: bool) {
        let state = self.state(step);
        if state.thread_id.is_some() {
            return;
        }
        state.thread_id = Some(thread);
        if self.run.team.is_none() || awaiting {
            return;
        }
        self.delivered(step);
        self.state(step).pending_message = None;
        if self.remedy(step) == Some(WorkflowRemedy::Continue) {
            let reason = texts::stopped_by_user(self.lang);
            self.attention(step, WorkflowRemedy::Continue, reason);
        }
    }

    /// A send the agent confirmed after the step was stopped. It reached the agent, so Continue
    /// goes on in that session without it and without a confirmation of non-delivery. Returns
    /// whether anything changed.
    pub(super) fn sent_late(&mut self, step: &str) -> bool {
        let Some(team) = &self.run.team else {
            return false;
        };
        let marked = team.unknown_delivery.iter().any(|s| s == step)
            || team.queued.iter().any(|s| s == step);
        if !marked {
            return false;
        }
        self.delivered(step);
        self.state(step).pending_message = None;
        if self.remedy(step) == Some(WorkflowRemedy::Continue) {
            let reason = texts::stopped_by_user(self.lang);
            self.attention(step, WorkflowRemedy::Continue, reason);
        }
        true
    }

    /// The message of a team step reached the agent: nothing of it is unknown any more.
    pub(super) fn delivered(&mut self, step: &str) {
        if let Some(team) = &mut self.run.team {
            team.queued.retain(|s| s != step);
            team.unknown_delivery.retain(|s| s != step);
        }
    }

    /// What an agent said later about a team message it was given. Applies while the step waits
    /// for that confirmation, also after a stop or an error paused it with the message's delivery
    /// unknown. The caller has checked that the receipt is for that message, not an earlier one.
    /// Returns whether anything changed.
    pub(super) fn receipt(
        &mut self,
        step: &str,
        reply: Option<arco_agent_api::SubmissionReply>,
    ) -> bool {
        use arco_agent_api::SubmissionReply as R;
        let awaiting = self.run.team.as_ref().is_some_and(|t| {
            t.queued.iter().any(|s| s == step) || t.unknown_delivery.iter().any(|s| s == step)
        });
        if !awaiting {
            return false;
        }
        let open = matches!(
            self.state_ref(step).status,
            S::Running | S::AwaitingInput | S::Queued
        );
        // Paused on Continue in a run that goes on: the receipt says what Continue does.
        let paused = !open
            && self.run.status != WorkflowRunStatus::Stopped
            && self.remedy(step) == Some(WorkflowRemedy::Continue);
        match reply {
            Some(R::Received) => {
                self.delivered(step);
                self.state(step).pending_message = None;
                if paused {
                    // The agent has it: Continue goes on in its session and never sends it again.
                    let reason = texts::received_while_paused(self.lang);
                    self.attention(step, WorkflowRemedy::Continue, reason);
                }
            }
            Some(R::Rejected) => {
                // Refused: the text stays for an ordinary retry.
                if let Some(team) = &mut self.run.team {
                    team.queued.retain(|s| s != step);
                    team.unknown_delivery.retain(|s| s != step);
                }
                if open || paused {
                    let reason = texts::delivery_failed(self.lang, "the agent refused the message");
                    self.attention(step, WorkflowRemedy::Continue, reason);
                }
            }
            Some(R::Unknown) | None => {
                self.unknown_delivery(step);
                if open {
                    let reason = texts::delivery_unknown(self.lang);
                    self.attention(step, WorkflowRemedy::Continue, reason);
                }
            }
        }
        true
    }

    /// Starting or writing to the step's session failed. `spent` says that the agent may have
    /// the message anyway.
    pub(super) fn delivery_failed(&mut self, step: &str, error: &str, spent: bool) {
        if self.state(step).status != S::Queued {
            return;
        }
        if self.run.team.is_none() {
            if spent {
                self.state(step).pending_message = None;
            }
            let reason = texts::delivery_failed(self.lang, error);
            return self.attention(step, WorkflowRemedy::Continue, reason);
        }
        if spent {
            // Keep the exact text: only a confirmed non-delivery may send it again.
            self.unknown_delivery(step);
            let reason = format!(
                "{} {}",
                texts::delivery_unknown(self.lang),
                texts::delivery_failed(self.lang, error)
            );
            return self.attention(step, WorkflowRemedy::Continue, reason);
        }
        let reason = texts::delivery_failed(self.lang, error);
        self.attention(step, WorkflowRemedy::Continue, reason);
    }

    /// A team step's settings differ from the agreed ones. Nothing was written.
    pub(super) fn drifted(&mut self, step: &str, drift: Vec<WorkflowSettingDrift>) {
        if self.state(step).status != S::Queued {
            return;
        }
        let reason = texts::settings_drift(self.lang, &drift);
        if let Some(team) = &mut self.run.team {
            team.drift.retain(|d| d.step_id != step);
            team.drift.extend(drift);
        }
        self.attention(step, WorkflowRemedy::Continue, reason);
    }

    /// The user changed settings in a team step's session and the agent confirmed them. They
    /// become the step's effective settings. The roster keeps the values agreed at launch.
    /// Only the settings the user changed count; a difference elsewhere stays drift.
    pub(super) fn settings_confirmed(
        &mut self,
        step: &str,
        changes: &[(String, String)],
        confirmed_full: bool,
    ) -> bool {
        let Some(mut settings) = self.effective(step) else {
            return false;
        };
        let harness = self
            .member(step)
            .and_then(|m| m.agent_id.as_deref())
            .map(arco_proto::harness_of);
        let magpie_mode = harness == Some("magpie")
            && changes.iter().any(|(id, v)| id == "mode" && !v.is_empty());
        let before = settings.clone();
        for (id, value) in changes {
            if id == arco_proto::CHILD_SESSIONS_OPTION || value.is_empty() {
                continue;
            }
            // Codex's two names for its sandbox: the one chosen replaces the other.
            if harness == Some("codex") {
                match id.as_str() {
                    "sandbox" => drop(settings.remove("permissions")),
                    "permissions" => drop(settings.remove("sandbox")),
                    _ => {}
                }
            }
            settings.insert(id.clone(), value.clone());
        }
        if settings == before && !magpie_mode {
            return false;
        }
        if let Some(team) = &mut self.run.team {
            if magpie_mode {
                team.magpie_grants
                    .get_or_insert_default()
                    .insert(step.into(), confirmed_full);
            }
            team.settings.insert(step.into(), settings);
        }
        true
    }

    /// The step's session finished a turn normally with `answer` as its last message.
    #[cfg(test)]
    pub(super) fn completed(&mut self, step: &str, answer: &str) {
        self.completed_turn(step, answer, answer);
    }

    pub(super) fn checked_turn(
        &mut self,
        step: &str,
        answer: &str,
        whole: &str,
        proof: Option<arco_proto::rpc::TeamEvidence>,
        metrics: arco_proto::rpc::WorkflowMetrics,
    ) {
        if !matches!(
            self.state_ref(step).status,
            S::Queued | S::Running | S::AwaitingInput
        ) {
            return;
        }
        if self.run.team.is_some() {
            let total = self.state(step).metrics.get_or_insert_default();
            total.elapsed_ms = total.elapsed_ms.saturating_add(metrics.elapsed_ms);
            for (sum, n) in [
                (&mut total.input, metrics.input),
                (&mut total.output, metrics.output),
            ] {
                if let Some(n) = n {
                    *sum = Some(sum.unwrap_or(0).saturating_add(n));
                }
            }
        }
        if let Some(proof) = proof {
            let failure = proof.failure.clone();
            if step == TEAM_VERIFIER
                && let Some(t) = &mut self.run.team
            {
                t.evidence = Some(proof);
            }
            if let Some(reason) = failure {
                self.delivered(step);
                self.state(step).pending_message = None;
                return self.invalidate(&reason);
            }
        }
        self.completed_turn(step, answer, whole);
    }

    pub(super) fn invalidate(&mut self, why: &str) {
        let Some(team) = &mut self.run.team else {
            return;
        };
        team.passed_reviews = 0;
        team.blocked = None;
        let proof = team.evidence.get_or_insert_default();
        proof.failure = Some(why.to_owned());
        self.run.attention.clear();
        for state in self
            .run
            .steps
            .iter_mut()
            .skip_while(|s| s.step_id != TEAM_VERIFIER)
        {
            state.status = S::Pending;
            state.result = None;
        }
        self.attention(TEAM_VERIFIER, WorkflowRemedy::Continue, why.to_owned());
    }

    /// The same, with `whole` holding every final answer of the turn. Only a coordinator's plan
    /// reads it: a direct answer and a plan may come as two messages of one turn.
    pub(super) fn completed_turn(&mut self, step: &str, answer: &str, whole: &str) {
        let state = self.state(step);
        if !matches!(state.status, S::Queued | S::Running | S::AwaitingInput) {
            // A chat the user continued after the step was done, or a stopped step.
            return;
        }
        let summary = reports::record(self.home, &self.run.id, self.state_ref(step), answer);
        let state = self.state(step);
        state.result = Some(summary);
        state.pending_message = None;
        if let Some(team) = &mut self.run.team {
            // A completed turn had its message.
            team.queued.retain(|s| s != step);
            team.unknown_delivery.retain(|s| s != step);
            team.truncated.retain(|s| s != step);
            if answer.len() > PREVIEW_BYTES {
                team.truncated.push(step.into());
            }
            if step == TEAM_COORDINATOR && team.selection.is_none() {
                return self.plan(step, whole);
            }
        }
        if self.has_feedback(step) {
            self.state(step).status = S::Pending;
            return self.schedule(step);
        }
        let targets = self.step(step).send_back.clone();
        if targets.is_empty() {
            return self.finish(step);
        }
        let blocking = self.is_review(step);
        let consensus = self.consensus(step);
        let verdict = if consensus {
            let aliases: Vec<_> = (0..targets.len()).map(|i| format!("P{}", i + 1)).collect();
            let mut parsed = texts::parse_verdict_with(answer, &aliases, false);
            if let Verdict::Fail(groups) = &mut parsed {
                for (id, _) in groups {
                    let index = aliases
                        .iter()
                        .position(|alias| alias == id)
                        .expect("validated review target");
                    id.clone_from(&targets[index]);
                }
            }
            if !matches!(parsed, Verdict::Unreadable) {
                let body = answer
                    .rsplit_once("```arco-review")
                    .map_or(answer, |(s, _)| s)
                    .trim();
                if body.is_empty() {
                    parsed = Verdict::Unreadable;
                } else {
                    let clean =
                        reports::record(self.home, &self.run.id, self.state_ref(step), body);
                    self.state(step).result = Some(clean);
                }
            }
            parsed
        } else {
            texts::parse_verdict_with(answer, &targets, blocking)
        };
        if blocking {
            self.record_review(
                match &verdict {
                    Verdict::Pass => "pass",
                    Verdict::Fail(_) => "revise",
                    Verdict::Blocked(_) => "blocked",
                    Verdict::Unreadable => "invalid",
                },
                answer,
            );
        }
        match verdict {
            Verdict::Pass => self.pass(step),
            Verdict::Fail(groups) => {
                if blocking
                    && self
                        .run
                        .team
                        .as_ref()
                        .and_then(|t| t.policy.as_ref())
                        .is_some_and(|p| p.review == TeamReview::Once)
                {
                    return self.attention(
                        step,
                        WorkflowRemedy::Decide,
                        texts::once_failed(self.lang),
                    );
                }
                if consensus && let Some(reason) = self.consensus_limit(&groups) {
                    return self.attention(step, WorkflowRemedy::Decide, reason);
                }
                self.reject(step, groups, false)
            }
            Verdict::Blocked(reason) => {
                let text = texts::review_blocked(self.lang, &reason);
                if let Some(team) = &mut self.run.team {
                    team.blocked = Some(reason);
                }
                // No automatic retry, and no send-back is used.
                self.attention(step, WorkflowRemedy::Continue, text);
            }
            Verdict::Unreadable => {
                if self.strict_review(step) {
                    let text = self.message(self.step(step));
                    self.state(step).pending_message = Some(text);
                    return self.attention(
                        step,
                        WorkflowRemedy::Continue,
                        texts::retry_review(self.lang),
                    );
                }
                let reason = texts::unreadable_verdict(self.lang);
                self.attention(step, WorkflowRemedy::Decide, reason);
            }
        }
    }

    fn consensus(&self, step: &str) -> bool {
        step == TEAM_SYNTHESIS
            && self.run.team.is_some()
            && self
                .run
                .template
                .team
                .as_ref()
                .is_some_and(|t| t.consensus == Some(true))
            && !self.step(step).send_back.is_empty()
    }

    // Several delegated tasks may share one specialist. Check all targets
    // before issuing any work, so an exhausted budget pauses the whole round.
    fn consensus_limit(&self, groups: &[(String, Vec<String>)]) -> Option<String> {
        let team = self.run.team.as_ref()?;
        let keys = team.selection.as_ref()?;
        let mut totals = BTreeMap::<&str, (u32, u32)>::new();
        let mut disputes = Vec::with_capacity(groups.len());
        for (at, id) in keys.iter().enumerate() {
            let role = team
                .assignments
                .get(at)
                .map_or(id.as_str(), |a| a.role.as_str());
            let (spent, proposed) = totals.entry(role).or_default();
            *spent += self.state_ref(id).sent_back;
            if let Some((_, comments)) = groups.iter().find(|(key, _)| key == id) {
                *proposed += 1;
                disputes.push((at + 1, role, self.step(id), comments));
            }
        }
        if !disputes.iter().any(|&(_, role, step, _)| {
            let (spent, proposed) = totals[role];
            spent + proposed > step.send_back_limit
        }) {
            return None;
        }
        // The round has not been dispatched. Show every objection here and
        // leave the send-back history and counters untouched.
        let mut reason = String::from(match self.lang {
            Lang::Zh => "本轮超出自动退回上限，尚未派发。请接受当前结论或手动指定专员继续修改。",
            Lang::En => {
                "This round exceeds the automatic return budget. No revisions were sent. Accept the current conclusion or request a manual revision."
            }
        });
        for (number, role, step, comments) in disputes {
            let (spent, proposed) = totals[role];
            let limit = step.send_back_limit;
            let name = &step.title;
            let note = cut(&comments.join(" "), 512);
            let _ = match self.lang {
                Lang::Zh => write!(
                    reason,
                    "\nP{number}「{name}」已退回 {spent}/{limit} 次，本轮需 {proposed} 次。分歧：{note}"
                ),
                Lang::En => write!(
                    reason,
                    "\nP{number} {name} ({spent}/{limit} used, {proposed} requested): {note}"
                ),
            };
        }
        Some(reason)
    }

    fn is_review(&self, step: &str) -> bool {
        self.member(step)
            .is_some_and(|m| m.role == WorkflowTeamRole::Reviewer)
    }

    fn strict_review(&self, step: &str) -> bool {
        self.is_review(step)
            && matches!(
                self.run
                    .team
                    .as_ref()
                    .and_then(|t| t.policy.as_ref())
                    .map(|p| &p.review),
                Some(TeamReview::Fixed(_) | TeamReview::Dimensions(_) | TeamReview::ByDiff)
            )
    }

    /// Review topics have distinct sessions but share one revision budget.
    fn used_limit(&self, step: &str) -> u32 {
        if !self.is_review(step) {
            return self.state_ref(step).send_back_used;
        }
        self.run
            .steps
            .iter()
            .filter(|s| self.is_review(&s.step_id))
            .map(|s| s.send_back_used)
            .sum()
    }

    fn split_reviews(&mut self) {
        let Some(team) = &mut self.run.team else {
            return;
        };
        let Some(TeamReview::Dimensions(topics)) = team.policy.as_ref().map(|p| &p.review) else {
            return;
        };
        if topics.len() <= 1 {
            return;
        }
        let Some(member) = team
            .members
            .iter()
            .find(|m| m.role_id == TEAM_REVIEWER)
            .cloned()
        else {
            return;
        };
        let graph = &mut self.run.template.steps;
        let Some(at) = graph.iter().position(|s| s.id == TEAM_REVIEWER) else {
            return;
        };
        let mut extra = Vec::new();
        let mut next = TEAM_REVIEWER.to_owned();
        for i in (1..topics.len()).rev() {
            let mut id = format!("review-topic-{i}");
            while team.members.iter().any(|m| m.role_id == id) {
                id.push('_');
            }
            let mut def = graph[at].clone();
            def.id = id.clone();
            def.title = format!("{} · {i}", def.title);
            def.next = vec![next];
            if let Some(notes) = &mut self.run.step_tasks
                && let Some(note) = notes.get(TEAM_REVIEWER).cloned()
            {
                notes.insert(id.clone(), note);
            }
            team.members.push(WorkflowTeamMember {
                role_id: id.clone(),
                title: def.title.clone(),
                ..member.clone()
            });
            next = id;
            extra.push(def);
        }
        graph
            .iter_mut()
            .find(|s| s.id == TEAM_VERIFIER)
            .expect("verification before review")
            .next = vec![next];
        extra.reverse();
        self.run
            .steps
            .splice(at..at, extra.iter().map(|s| new_state(&s.id)));
        graph.splice(at..at, extra);
    }

    fn record_review(&mut self, verdict: &str, answer: &str) {
        let turn = self
            .run
            .steps
            .iter()
            .filter(|s| self.is_review(&s.step_id))
            .map(|s| s.rounds)
            .sum();
        let Some(team) = &mut self.run.team else {
            return;
        };
        let records = &mut team.review_records;
        if records.len() >= 100 {
            records.remove(0);
        }
        records.push(TeamReviewRecord {
            turn,
            pass_index: team.passed_reviews + 1,
            verdict: verdict.into(),
            summary: cut(
                answer
                    .rsplit_once("```arco-review")
                    .map_or(answer, |(summary, _)| summary)
                    .trim(),
                768,
            ),
        });
    }

    fn pass(&mut self, step: &str) {
        if self.is_review(step)
            && let Some(team) = &mut self.run.team
        {
            team.passed_reviews += 1;
            let required = match team.policy.as_ref().map(|p| &p.review) {
                Some(TeamReview::Fixed(n)) => *n,
                Some(TeamReview::ByDiff) => {
                    team.evidence.as_ref().map_or(1, |e| e.topics.len() as u32)
                }
                _ => 1,
            };
            if team.passed_reviews < required {
                self.state(step).status = S::Pending;
                return self.schedule(step);
            }
        }
        self.finish(step);
    }

    /// Read the plan once. Generated instructions need a separate user decision.
    fn plan(&mut self, step: &str, answer: &str) {
        let (members, mode) = match &self.run.team {
            Some(team) => (team.members.clone(), team.mode),
            None => return,
        };
        let roster: Vec<String> = members
            .iter()
            .filter(|m| m.role == WorkflowTeamRole::Specialist)
            .map(|m| m.role_id.clone())
            .collect();
        let delegate = self
            .run
            .team
            .as_ref()
            .and_then(|t| t.policy.as_ref())
            .is_some_and(|p| p.route == TeamRoute::Delegate);
        let required = |id: &str| {
            self.run
                .template
                .team
                .as_ref()
                .is_some_and(|t| t.required(id))
        };
        let parsed = if delegate {
            match team::assignments(answer, &roster, mode).and_then(|mut tasks| {
                for id in roster.iter().filter(|id| required(id)) {
                    if !tasks.iter().any(|a| a.role == *id) {
                        let task = match self.lang {
                            Lang::Zh => "按已保存的专员职责独立完成原任务中的相关部分。",
                            Lang::En => "Apply the saved specialist brief to the relevant part of the original task.",
                        };
                        tasks.push(arco_proto::rpc::TeamAssignment {
                            role: id.clone(),
                            task: task.into(),
                        });
                    }
                }
                if tasks.len() > arco_proto::rpc::MAX_TEAM_SPECIALISTS {
                    return Err("Include all pinned specialists within six tasks".into());
                }
                Ok(tasks)
            }) {
                Ok(tasks) if !tasks.is_empty() => {
                    self.run.team.as_mut().unwrap().assignments = tasks;
                    return self.attention(
                        step,
                        WorkflowRemedy::Decide,
                        texts::confirm_plan(self.lang),
                    );
                }
                Ok(_) => Ok(team::Plan {
                    specialists: Vec::new(),
                }),
                Err(reason) => Err(reason),
            }
        } else {
            team::parse_plan(answer, &roster, mode).map(|p| team::Plan {
                specialists: roster
                    .iter()
                    .filter(|id| required(id) || p.specialists.contains(id))
                    .cloned()
                    .collect(),
            })
        };
        let plan = match parsed {
            Ok(plan) => plan,
            Err(reason) => {
                let title = self.step(step).title.clone();
                let correction = texts::plan_correction(
                    self.lang,
                    &self.run.template.name,
                    &title,
                    &reason,
                    &roster,
                    delegate,
                );
                self.state(step).pending_message = Some(correction);
                let text = texts::plan_rejected(self.lang, &reason);
                return self.attention(step, WorkflowRemedy::Continue, text);
            }
        };
        if plan.specialists.is_empty() && mode == arco_proto::rpc::WorkflowTeamMode::Analysis {
            let direct = team::without_plans(answer);
            let summary = reports::record(self.home, &self.run.id, self.state_ref(step), &direct);
            self.state(step).result = Some(summary);
            if let Some(team) = &mut self.run.team {
                team.truncated.retain(|id| id != step);
                if direct.len() > PREVIEW_BYTES {
                    team.truncated.push(step.to_owned());
                }
            }
        }
        self.expand(plan.specialists, members, mode);
    }

    fn expand(
        &mut self,
        selection: Vec<String>,
        members: Vec<WorkflowTeamMember>,
        mode: arco_proto::rpc::WorkflowTeamMode,
    ) {
        let step = TEAM_COORDINATOR;
        let Some(saved) = self.run.template.team.clone() else {
            let text = texts::plan_rejected(self.lang, "the run has no team");
            return self.attention(step, WorkflowRemedy::Continue, text);
        };
        let (first, added, result) =
            team::expansion(&saved, &members, mode, &selection, &self.step(step).next);
        self.step_mut(step).next = first;
        // Custom runs already contain delivery steps. Keep both arrays in execution order.
        self.run
            .steps
            .splice(1..1, added.iter().map(|s| new_state(&s.id)));
        self.run.template.steps.splice(1..1, added);
        if let Some(team) = &mut self.run.team {
            team.selection = Some(selection);
            team.result_step = result;
        }
        self.split_reviews();
        self.finish(step);
    }

    /// The turn driver handles idle after the confirmation grace period.
    pub(super) fn status(&mut self, step: &str, status: arco_proto::ThreadStatus) {
        use arco_proto::ThreadStatus as T;
        let current = self.state(step).status;
        match (status, current) {
            (T::AwaitingInput, S::Running | S::Queued) => {
                self.state(step).status = S::AwaitingInput;
            }
            (T::Running, S::AwaitingInput) => self.state(step).status = S::Running,
            (T::Error, S::Running | S::Queued | S::AwaitingInput) => {
                let reason = texts::session_error(self.lang);
                self.attention(step, WorkflowRemedy::Continue, reason);
            }
            _ => {}
        }
    }

    /// The idle check after [`Self::status`]: the session stopped without finishing a turn.
    pub(super) fn idle_timeout(&mut self, step: &str, rounds: u32) {
        let state = self.state(step);
        if matches!(state.status, S::Running | S::AwaitingInput) && state.rounds == rounds {
            let reason = texts::stopped_early(self.lang);
            self.attention(step, WorkflowRemedy::Continue, reason);
        }
    }

    fn check_step(&self, step: &str) -> Result<()> {
        if matches!(
            self.run.status,
            WorkflowRunStatus::Stopped | WorkflowRunStatus::Done
        ) {
            return Err(bad_request("This workflow has ended"));
        }
        if !self.run.steps.iter().any(|s| s.step_id == step) {
            return Err(bad_request("Unknown workflow step"));
        }
        Ok(())
    }

    fn add_assignment(&mut self, step: &str, role: &str, task: &str) -> Result<()> {
        let team = self
            .run
            .team
            .as_ref()
            .ok_or_else(|| bad_request("Not a team"))?;
        let selected = team
            .selection
            .as_ref()
            .ok_or_else(|| bad_request("Wait for dispatch"))?;
        let current_join = if self
            .run
            .template
            .steps
            .iter()
            .any(|s| s.id == TEAM_SYNTHESIS)
        {
            TEAM_SYNTHESIS
        } else {
            TEAM_AUTHOR
        };
        if step != current_join
            || self.state_ref(step).status != S::Pending
            || selected.is_empty()
            || selected.len() >= 12
            || task.trim().is_empty()
            || task.len() > 2048
            || task.contains('\0')
            || !selected
                .iter()
                .any(|id| self.state_ref(id).status != S::Done)
        {
            return Err(bad_request(
                "Add a task only while specialists are working (12 tasks, 2 KiB each)",
            ));
        }
        let mut member = self
            .member(role)
            .filter(|m| m.role == WorkflowTeamRole::Specialist)
            .ok_or_else(|| bad_request("Use a confirmed specialist"))?
            .clone();
        let saved = self
            .run
            .template
            .team
            .as_ref()
            .ok_or_else(|| bad_request("Missing roster"))?;
        let source = saved
            .specialists
            .iter()
            .find(|s| s.id == role)
            .ok_or_else(|| bad_request("Missing specialist"))?;
        // Copies created for earlier jobs are never a source of inherited instructions.
        if !team
            .policy
            .as_ref()
            .is_some_and(|p| p.route == TeamRoute::Delegate)
            || selected.iter().any(|id| id == role)
        {
            return Err(bad_request(
                "Choose the original specialist in a delegated run",
            ));
        }
        // Implementation initially skips synthesis for a single assignment.
        // A second report needs the same confirmed session as an initial pair.
        let discuss = saved.consensus == Some(true);
        let synthesis = if discuss && current_join == TEAM_AUTHOR {
            let confirmed = self
                .member(TEAM_SYNTHESIS)
                .filter(|m| m.role == WorkflowTeamRole::Synthesis && m.agent_id.is_some())
                .ok_or_else(|| bad_request("No confirmed synthesis role for discussion"))?;
            let mut synthesis = team::step_for(&saved.synthesis, confirmed);
            synthesis.next.push(TEAM_AUTHOR.into());
            Some(synthesis)
        } else {
            None
        };
        let mut def = team::step_for(source, &member);
        let mut id = format!("extra-{}", selected.len() + 1);
        while self.member(&id).is_some() {
            id.push('_')
        }
        def.id = id.clone();
        def.title = format!("{} · {}", def.title, selected.len() + 1);
        def.prompt
            .push_str("\n\n[Additional assignment from the user]\n");
        def.prompt.push_str(task);
        def.next.push(
            if discuss {
                TEAM_SYNTHESIS
            } else {
                current_join
            }
            .into(),
        );
        let at = self
            .run
            .steps
            .iter()
            .position(|s| s.step_id == current_join)
            .expect("validated join");
        if let Some(synthesis) = synthesis {
            for job in &mut self.run.template.steps[..at] {
                if selected.contains(&job.id) {
                    job.next.clone_from(&def.next);
                }
            }
            self.run.steps.insert(at, new_state(TEAM_SYNTHESIS));
            self.run.template.steps.insert(at, synthesis);
        }
        if let Some(notes) = &mut self.run.step_tasks
            && let Some(note) = notes.get(role).cloned()
        {
            notes.insert(id.clone(), note);
        }
        member.role_id = id.clone();
        member.title = def.title.clone();
        let state = self.run.team.as_mut().unwrap();
        state.members.push(member);
        state.assignments.push(arco_proto::rpc::TeamAssignment {
            role: role.to_owned(),
            task: task.to_owned(),
        });
        state.selection.as_mut().unwrap().push(id.clone());
        self.run
            .template
            .team
            .as_mut()
            .unwrap()
            .specialists
            .push(def.clone());
        self.step_mut(TEAM_COORDINATOR).next.push(id.clone());
        self.run.steps.insert(at, new_state(&id));
        self.run.template.steps.insert(at, def);
        if discuss {
            let targets = predecessors(self.run, TEAM_SYNTHESIS);
            team::enable_consensus(self.step_mut(TEAM_SYNTHESIS), targets);
        }
        self.schedule(&id);
        Ok(())
    }

    /// A team operation names the run version it was decided on, so that a late one cannot act on
    /// a later round. An ordinary workflow checks it only when it is given.
    pub(super) fn check_version(&self, version: Option<i64>) -> Result<()> {
        check_version(self.run, version)
    }
}

pub(super) fn check_version(run: &WorkflowRun, version: Option<i64>) -> Result<()> {
    match version {
        Some(v) if v != run.updated_at => Err(bad_request(
            "The run changed since this was shown. Review it again.",
        )),
        None if run.team.is_some() => Err(bad_request(
            "Reload the run: this decision does not name the version it was made on.",
        )),
        _ => Ok(()),
    }
}

impl Machine<'_> {
    pub(super) fn decide(
        &mut self,
        step: &str,
        decision: WorkflowDecision,
        note: Option<&str>,
        version: Option<i64>,
    ) -> Result<()> {
        self.check_step(step)?;
        self.check_version(version)?;
        let status = self.state_ref(step).status;
        if let WorkflowDecision::AddTask { role, task } = &decision {
            return self.add_assignment(step, role, task);
        }
        if step == TEAM_VERIFIER
            && status == S::NeedsAttention
            && decision == WorkflowDecision::SendBack
            && self
                .run
                .team
                .as_ref()
                .and_then(|t| t.evidence.as_ref())
                .is_some_and(|e| e.failure.is_some())
            && self.state_ref(step).pending_message.is_none()
        {
            let note = note
                .filter(|n| !n.trim().is_empty())
                .ok_or_else(|| bad_request("Explain the required changes"))?;
            if self.state_ref(TEAM_ACCEPTANCE).send_back_used
                >= self.step(TEAM_ACCEPTANCE).send_back_limit
            {
                return Err(bad_request("No manual returns left"));
            }
            self.clear_attention(step);
            self.state(step).status = S::Pending;
            self.reject(
                TEAM_ACCEPTANCE,
                vec![(TEAM_AUTHOR.into(), vec![note.into()])],
                true,
            );
            return Ok(());
        }
        let deciding = status == S::AwaitingDecision
            || (status == S::NeedsAttention && self.remedy(step) == Some(WorkflowRemedy::Decide));
        if !deciding {
            return Err(bad_request("This step is not waiting for a decision"));
        }
        if step == TEAM_COORDINATOR
            && self
                .run
                .team
                .as_ref()
                .is_some_and(|t| t.selection.is_none() && !t.assignments.is_empty())
        {
            if decision != WorkflowDecision::Dispatch {
                return Err(bad_request(
                    "Review and confirm the proposed assignments first",
                ));
            }
            let (ids, members, mode) = team::authorize_assignments(self.run, self.lang)?;
            self.clear_attention(step);
            self.expand(ids, members, mode);
            return Ok(());
        }
        let targets = match decision {
            WorkflowDecision::Integrate => {
                if step != TEAM_AUTHOR
                    || self.state_ref(step).rounds != 0
                    || !self
                        .run
                        .team
                        .as_ref()
                        .and_then(|t| t.policy.as_ref())
                        .is_some_and(|p| p.writers.is_some())
                {
                    return Err(bad_request("No worktrees waiting for integration"));
                }
                self.state(step).status = S::Pending;
                self.schedule_confirmed(step);
                return Ok(());
            }
            WorkflowDecision::AddTask { .. } => unreachable!(),
            WorkflowDecision::AcceptReport => {
                if step != arco_proto::rpc::TEAM_ACCEPTANCE
                    || self
                        .run
                        .team
                        .as_ref()
                        .is_none_or(|t| t.policy.as_ref().is_some_and(|p| p.check.is_some()))
                {
                    return Err(bad_request("No manual report to accept"));
                }
                self.clear_attention(step);
                self.finish(step);
                return Ok(());
            }
            WorkflowDecision::Dispatch => {
                return Err(bad_request("No dispatch is waiting for approval"));
            }
            WorkflowDecision::Approve => {
                if self.run.team.is_some() && step == TEAM_AUTHOR {
                    return Err(bad_request("Confirm integration explicitly"));
                }
                if step == arco_proto::rpc::TEAM_ACCEPTANCE
                    && self
                        .run
                        .team
                        .as_ref()
                        .is_some_and(|t| t.policy.as_ref().is_none_or(|p| p.check.is_none()))
                {
                    return Err(bad_request(
                        "Acknowledge the report without a host test explicitly",
                    ));
                }
                if self.strict_review(step) {
                    return Err(bad_request("This check requires a valid reviewer verdict"));
                }
                self.clear_attention(step);
                if self.is_review(step) {
                    self.record_review("manual", note.unwrap_or_default());
                }
                self.finish(step);
                return Ok(());
            }
            WorkflowDecision::SendBack => self.step(step).send_back.clone(),
            WorkflowDecision::SendBackTo { target } => {
                if !self.step(step).send_back.contains(&target) {
                    return Err(bad_request("Choose a configured send-back target"));
                }
                vec![target]
            }
        };
        if targets.is_empty() {
            let reason = texts::no_send_back_target(self.lang);
            self.attention(step, WorkflowRemedy::Decide, reason);
            return Ok(());
        }
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if self.run.team.is_some() {
            // The author needs to know what to change, from whom: a reason is required.
            if note.is_none() {
                return Err(bad_request(
                    "Say what should change before sending the work back",
                ));
            }
            // Past the limit the decision stays open, so the work can still be approved.
            if self.used_limit(step) >= self.step(step).send_back_limit {
                return Err(bad_request(
                    "No send-backs are left. Approve the work or stop the run.",
                ));
            }
        }
        self.clear_attention(step);
        let comment = note.map_or_else(|| texts::sent_back_by_hand(self.lang), str::to_owned);
        let groups = targets.into_iter().map(|t| (t, vec![comment.clone()]));
        self.reject(step, groups.collect(), true);
        Ok(())
    }

    /// Changes how many rounds `step` may send back. Raising it over the used count resumes a
    /// run that paused on the limit.
    pub(super) fn set_limit(&mut self, step: &str, limit: u32) -> Result<()> {
        self.check_step(step)?;
        if limit > super::MAX_LIMIT {
            return Err(bad_request(format!(
                "A step may send back at most {} times",
                super::MAX_LIMIT
            )));
        }
        let used = self.used_limit(step);
        if limit < used {
            return Err(bad_request(
                "The limit cannot be lower than the send-backs already used",
            ));
        }
        let reviewer = self.is_review(step);
        if reviewer && let Some(team) = &self.run.team {
            // Only review topics share credit. Synthesis also has send-back edges.
            for member in team
                .members
                .iter()
                .filter(|m| m.role == WorkflowTeamRole::Reviewer)
            {
                if let Some(def) = self
                    .run
                    .template
                    .steps
                    .iter_mut()
                    .find(|s| s.id == member.role_id)
                {
                    def.send_back_limit = limit;
                }
            }
        } else {
            self.step_mut(step).send_back_limit = limit;
        }
        if limit > used {
            // A shared budget can be edited on any topic. Resume the actual waiter.
            let waiting = self
                .run
                .attention
                .iter()
                .find(|a| {
                    a.remedy == WorkflowRemedy::RaiseLimit
                        && (a.step_id == step || (reviewer && self.is_review(&a.step_id)))
                })
                .map(|a| a.step_id.clone());
            if let Some(id) = waiting {
                self.clear_attention(&id);
                self.send_back(&id);
            }
        }
        Ok(())
    }

    /// Acts on a paused step the way its remedy says. `not_delivered` confirms that the user
    /// found no submission of a message whose delivery is unknown.
    pub(super) fn resume(
        &mut self,
        step: &str,
        not_delivered: bool,
        version: Option<i64>,
    ) -> Result<()> {
        self.check_step(step)?;
        self.check_version(version)?;
        if let Some(team) = &self.run.team
            && not_delivered != team.unknown_delivery.iter().any(|s| s == step)
        {
            return Err(bad_request(
                "Check the delivery state before resuming this step",
            ));
        }
        match self.remedy(step) {
            Some(WorkflowRemedy::RaiseLimit) if self.run.team.is_some() => Err(bad_request(
                "Use setLimit to authorize additional revisions",
            )),
            Some(WorkflowRemedy::RaiseLimit) => {
                let limit = self.used_limit(step) + 1;
                self.set_limit(step, limit)
            }
            Some(WorkflowRemedy::Continue) => {
                if step == TEAM_VERIFIER
                    && self
                        .run
                        .team
                        .as_ref()
                        .and_then(|t| t.evidence.as_ref())
                        .is_some_and(|p| p.failure.is_some())
                    && self.state_ref(step).pending_message.is_none()
                {
                    self.clear_attention(step);
                    self.state(step).status = S::Pending;
                    self.schedule(step);
                    return Ok(());
                }
                let reviewer = self.is_review(step);
                if let Some(team) = &mut self.run.team {
                    if team.unknown_delivery.iter().any(|s| s == step) {
                        team.unknown_delivery.retain(|s| s != step);
                    }
                    team.drift.retain(|d| d.step_id != step);
                    if reviewer && team.blocked.take().is_some() {
                        self.clear_attention(step);
                        return Ok(self.recheck_blocked(step));
                    }
                }
                self.clear_attention(step);
                self.continue_step(step);
                Ok(())
            }
            Some(WorkflowRemedy::Decide) => Err(bad_request("Approve or send back this step")),
            None => Err(bad_request("This step is not paused")),
        }
    }

    /// A blocked review goes on with a fresh verification, then a review. The author is not
    /// touched and no send-back is used.
    fn recheck_blocked(&mut self, review: &str) {
        self.reset_between(&[TEAM_VERIFIER.to_owned()], review);
        if let Some(team) = &mut self.run.team {
            team.passed_reviews = 0;
            team.evidence = None;
        }
        self.state(review).status = S::Pending;
        let verify = self.state(TEAM_VERIFIER);
        if verify.status == S::Done {
            verify.status = S::Pending;
        }
        self.schedule(TEAM_VERIFIER);
    }

    pub(super) fn stop_step(&mut self, step: &str) -> Result<()> {
        self.check_step(step)?;
        let state = self.state(step);
        if !matches!(state.status, S::Queued | S::Running | S::AwaitingInput) {
            return Err(bad_request("This step is not running"));
        }
        if self.unconfirmed(step) {
            // The write may be in flight. Its text stays for a confirmed retry.
            self.unknown_delivery(step);
            let reason = texts::delivery_unknown(self.lang);
            return Ok(self.attention(step, WorkflowRemedy::Continue, reason));
        }
        self.state(step).pending_message = None;
        let reason = texts::stopped_by_user(self.lang);
        self.attention(step, WorkflowRemedy::Continue, reason);
        Ok(())
    }

    /// A team step whose last message the agent may or may not have.
    fn unconfirmed(&self, step: &str) -> bool {
        let Some(team) = &self.run.team else {
            return false;
        };
        let state = self.state_ref(step);
        state.pending_message.is_some()
            && (state.status == S::Queued || team.queued.iter().any(|s| s == step))
    }

    pub(super) fn unknown_delivery(&mut self, step: &str) {
        if let Some(team) = &mut self.run.team {
            team.queued.retain(|s| s != step);
            if !team.unknown_delivery.iter().any(|s| s == step) {
                team.unknown_delivery.push(step.into());
            }
        }
    }

    /// The step's session did not stop when asked. A stopped run stays stopped and keeps the
    /// step stopped too: the reason says that its session needs its own stop.
    pub(super) fn still_running(&mut self, step: &str, error: Option<&str>) {
        let reason = texts::still_running(self.lang, error);
        if self.run.status != WorkflowRunStatus::Stopped {
            return self.attention(step, WorkflowRemedy::Continue, reason);
        }
        self.run.attention.retain(|a| a.step_id != step);
        self.run.attention.push(WorkflowAttention {
            step_id: step.into(),
            reason,
            remedy: WorkflowRemedy::Continue,
        });
    }

    pub(super) fn stop(&mut self) {
        // A late stop leaves a finished run finished.
        if self.run.status == WorkflowRunStatus::Done {
            return;
        }
        for state in &mut self.run.steps {
            if matches!(state.status, S::Pending | S::Done | S::Stopped) {
                continue;
            }
            state.pending_message = None;
            state.status = S::Stopped;
        }
        self.run.attention.clear();
        self.run.status = WorkflowRunStatus::Stopped;
    }

    /// After a restart nothing is attached: active steps wait for the user. Never resend.
    pub(super) fn restore(&mut self) {
        let interrupted: Vec<String> = self
            .run
            .steps
            .iter()
            .filter(|state| matches!(state.status, S::Queued | S::Running | S::AwaitingInput))
            .map(|state| state.step_id.clone())
            .collect();
        for step in interrupted {
            // A team start interrupted before its session was linked, a write that was not
            // recorded and a message still queued in the session are all unknown delivery.
            let unknown = self.run.team.is_some()
                && (self.unconfirmed(&step)
                    || (self.state_ref(&step).status == S::Queued
                        && self.state_ref(&step).thread_id.is_none()));
            if unknown {
                self.unknown_delivery(&step);
                let reason = texts::delivery_unknown(self.lang);
                self.attention(&step, WorkflowRemedy::Continue, reason);
                continue;
            }
            let reason = texts::interrupted_by_restart(self.lang);
            // The provider may have accepted a queued message before the crash.
            self.state(&step).pending_message = None;
            self.attention(&step, WorkflowRemedy::Continue, reason);
        }
    }

    /// Recomputes the run status. Call after every change.
    pub(super) fn refresh(&mut self) {
        if self.run.status == WorkflowRunStatus::Stopped {
            return;
        }
        let waiting = !self.run.attention.is_empty()
            || self
                .run
                .steps
                .iter()
                .any(|s| matches!(s.status, S::AwaitingDecision | S::AwaitingInput));
        self.run.status = if waiting {
            WorkflowRunStatus::NeedsAttention
        } else if self.run.steps.iter().all(|s| s.status == S::Done) {
            WorkflowRunStatus::Done
        } else {
            WorkflowRunStatus::Running
        };
    }

    fn continue_step(&mut self, step: &str) {
        let state = self.state(step);
        let Some(thread) = state.thread_id.clone() else {
            // The session was never created: start it again.
            state.status = S::Pending;
            state.rounds = state.rounds.saturating_sub(1);
            return self.schedule(step);
        };
        state.status = S::Queued;
        let text = state.pending_message.clone().unwrap_or_else(|| {
            texts::continue_text(self.lang, &self.run.template.name, &self.step(step).title)
        });
        let guard = self.guard(step);
        if guard.is_some() {
            self.state(step).pending_message = Some(text.clone());
        }
        self.effects.push(Effect::Send {
            step: step.into(),
            thread,
            text,
            guard,
        });
    }

    /// The member of a team step.
    fn member(&self, step: &str) -> Option<&WorkflowTeamMember> {
        let team = self.run.team.as_ref()?;
        team.members.iter().find(|m| m.role_id == step)
    }

    /// A team step's settings: the roster's, or the user's explicit choices since.
    pub(super) fn effective(&self, step: &str) -> Option<BTreeMap<String, String>> {
        let team = self.run.team.as_ref()?;
        let member = self.member(step)?;
        member.agent_id.as_ref()?;
        Some(
            team.settings
                .get(step)
                .cloned()
                .unwrap_or_else(|| member.options.clone()),
        )
    }

    fn guard(&self, step: &str) -> Option<Guard> {
        let member = self.member(step)?;
        Some(Guard {
            agent: member.agent_id.clone()?,
            account: member.account.clone(),
            magpie_full_access: self
                .run
                .team
                .as_ref()?
                .magpie_grants
                .as_ref()
                .and_then(|grants| grants.get(step).copied())
                .or(member.magpie_full_access)
                .unwrap_or(false),
            settings: self.effective(step)?,
        })
    }

    /// Starts or continues `step` when it may run now.
    fn schedule(&mut self, step: &str) {
        if !matches!(self.state(step).status, S::Pending | S::AwaitingFix) {
            // Already running: a merge reached from several branches starts once.
            return;
        }
        if !predecessors(self.run, step)
            .iter()
            .all(|p| self.state_ref(p).status == S::Done)
        {
            return;
        }
        if step == TEAM_AUTHOR
            && self.state_ref(step).rounds == 0
            && self.state_ref(step).pending_message.is_none()
            && self
                .run
                .team
                .as_ref()
                .and_then(|t| t.policy.as_ref())
                .is_some_and(|p| p.writers.is_some())
        {
            self.state(step).status = S::AwaitingDecision;
            return;
        }
        self.schedule_confirmed(step);
    }

    fn schedule_confirmed(&mut self, step: &str) {
        let def = self.step(step).clone();
        if def.kind == WorkflowStepKind::Human {
            self.consume_feedback(step);
            // A team's acceptance counts its rounds, so that a decision names the one it is for.
            if self.run.team.is_some() {
                self.state(step).rounds += 1;
            }
            self.state(step).status = S::AwaitingDecision;
            return;
        }
        let guard = self.guard(step);
        // Reuse a prepared discussion message or the exact text of a confirmed retry.
        let retained = guard
            .as_ref()
            .and_then(|_| self.state(step).pending_message.take());
        let text = retained.unwrap_or_else(|| self.message(&def));
        self.consume_feedback(step);
        let cwd = self
            .state(step)
            .cwd
            .clone()
            .unwrap_or_else(|| self.run.cwd.clone());
        let options = match &guard {
            Some(guard) => {
                let mut options = guard.settings.clone();
                options.insert(arco_proto::CHILD_SESSIONS_OPTION.into(), "disabled".into());
                options
            }
            None => def.options,
        };
        let state = self.state(step);
        state.rounds += 1;
        state.status = S::Queued;
        let effect = match state.thread_id.clone() {
            Some(thread) => {
                state.pending_message = Some(text.clone());
                Effect::Send {
                    step: def.id,
                    thread,
                    text,
                    guard,
                }
            }
            None => {
                if guard.is_some() {
                    state.pending_message = Some(text.clone());
                }
                Effect::Start {
                    step: def.id,
                    agent: def.agent_id.unwrap_or_default(),
                    cwd,
                    options,
                    text,
                    guard,
                }
            }
        };
        self.effects.push(effect);
    }

    fn has_feedback(&self, step: &str) -> bool {
        self.state_ref(step)
            .feedback
            .iter()
            .any(|f| self.state_ref(&f.from_step).send_back_used >= f.round)
    }

    fn consume_feedback(&mut self, step: &str) {
        let mut feedback = std::mem::take(&mut self.state(step).feedback);
        feedback.retain(|f| self.state_ref(&f.from_step).send_back_used < f.round);
        self.state(step).feedback = feedback;
    }

    /// Upstream results for a team step: agent reports, never the planner's answer. The review
    /// reads both the author's and the verification's report.
    fn team_upstream(&self, team: &WorkflowRunTeam, def: &WorkflowStep) -> Vec<(String, String)> {
        // The edge between topics orders checks. Never send another reviewer's conclusions.
        // A disputed report gets the peer evidence as well as the coordinator's question.
        // Preserve the proposal numbers in blind consultations.
        let exchange = self
            .state_ref(&def.id)
            .feedback
            .iter()
            .any(|f| self.consensus(&f.from_step));
        let from = if exchange {
            predecessors(self.run, TEAM_SYNTHESIS)
        } else if self.is_review(&def.id) {
            vec![TEAM_AUTHOR.into(), TEAM_VERIFIER.into()]
        } else {
            predecessors(self.run, &def.id)
        };
        from.into_iter()
            .filter(|id| id != TEAM_COORDINATOR)
            .enumerate()
            .filter_map(|(index, id)| {
                if id == def.id {
                    return None;
                }
                let (result, missing) =
                    reports::read(self.home, &self.run.id, self.state_ref(&id))?;
                let truncated =
                    missing || (result.len() <= PREVIEW_BYTES + 3 && team.truncated.contains(&id));
                let title = if (def.id == TEAM_SYNTHESIS || exchange)
                    && team
                        .policy
                        .as_ref()
                        .is_some_and(|p| p.route == TeamRoute::Consult)
                {
                    format!("Proposal {}", (b'A' + index as u8) as char)
                } else if let Some(path) = &self.state_ref(&id).cwd {
                    format!("{} · Worktree: {path}", self.step(&id).title)
                } else {
                    self.step(&id).title.clone()
                };
                let label = texts::report_label(self.lang, &title, truncated);
                Some((label, result))
            })
            .collect()
    }

    fn team_message(&self, team: &WorkflowRunTeam, def: &WorkflowStep) -> String {
        let state = self.state_ref(&def.id);
        let role = self
            .member(&def.id)
            .map_or(WorkflowTeamRole::Specialist, |m| m.role);
        let upstream = self.team_upstream(team, def);
        let review: Vec<(String, String)> = if self.consensus(&def.id) {
            def.send_back
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    let title = if team
                        .policy
                        .as_ref()
                        .is_some_and(|p| p.route == TeamRoute::Consult)
                    {
                        format!("Proposal {}", (b'A' + i as u8) as char)
                    } else {
                        self.step(id).title.clone()
                    };
                    (format!("P{}", i + 1), title)
                })
                .collect()
        } else {
            Vec::new()
        };
        let context = texts::Context {
            workflow: &self.run.template.name,
            step: &def.title,
            upstream: &upstream,
            review: &review,
        };
        let specialists: Vec<(String, String, String)> = match (&self.run.template.team, role) {
            (Some(saved), WorkflowTeamRole::Coordinator) => saved
                .specialists
                .iter()
                .map(|s| {
                    let title = if saved.required(&s.id) {
                        format!(
                            "{} ({})",
                            s.title,
                            match self.lang {
                                Lang::Zh => "必参加",
                                Lang::En => "required",
                            }
                        )
                    } else {
                        s.title.clone()
                    };
                    (s.id.clone(), title, s.prompt.clone())
                })
                .collect(),
            _ => Vec::new(),
        };
        let notes = texts::TeamNotes {
            role,
            evidence: team.evidence.as_ref(),
            policy: team.policy.as_ref(),
            passed: team.passed_reviews,
            mode: team.mode,
            specialists: &specialists,
            recheck: role == WorkflowTeamRole::Reviewer && state.send_back_used > 0,
        };
        if state.rounds == 0 {
            let turn = texts::TeamTurn::First {
                brief: &def.prompt,
                task: self.run.task.as_deref(),
                supplement: self
                    .run
                    .step_tasks
                    .as_ref()
                    .and_then(|notes| notes.get(&def.id))
                    .map(String::as_str),
            };
            return texts::team_message(self.lang, &context, turn, &notes);
        }
        if self.has_feedback(&def.id) {
            let due: Vec<_> = state
                .feedback
                .iter()
                .filter(|f| self.state_ref(&f.from_step).send_back_used >= f.round)
                .collect();
            // Who sent the work back: the user, also at a review, says so.
            let sources: Vec<String> = due
                .iter()
                .map(|f| {
                    let title = &self.step(&f.from_step).title;
                    let manual = team.send_back_notes.iter().any(|n| {
                        n.manual
                            && n.from_step == f.from_step
                            && n.to_step == def.id
                            && n.round == f.round
                    });
                    if manual {
                        texts::manual_source(self.lang, title)
                    } else {
                        title.clone()
                    }
                })
                .collect();
            let feedback: Vec<_> = due
                .iter()
                .zip(&sources)
                .map(|(f, source)| {
                    let from = self.step(&f.from_step);
                    texts::FeedbackText {
                        from: source,
                        round: if self.consensus(&from.id) {
                            state.sent_back
                        } else if self.is_review(&from.id) {
                            self.used_limit(&from.id)
                        } else {
                            f.round
                        },
                        limit: if self.consensus(&from.id) {
                            def.send_back_limit
                        } else {
                            from.send_back_limit
                        },
                        comments: from.carry_feedback.then_some(&f.comments[..]),
                    }
                })
                .collect();
            let turn = texts::TeamTurn::Feedback(&feedback);
            return texts::team_message(self.lang, &context, turn, &notes);
        }
        texts::team_message(self.lang, &context, texts::TeamTurn::Again, &notes)
    }

    /// The labelled message for the step's next round.
    fn message(&self, def: &WorkflowStep) -> String {
        if let Some(team) = &self.run.team
            && (team.mode != arco_proto::rpc::WorkflowTeamMode::Custom
                || self
                    .member(&def.id)
                    .is_some_and(|m| m.role != WorkflowTeamRole::Custom))
        {
            return self.team_message(team, def);
        }
        let state = self.state_ref(&def.id);
        let upstream: Vec<(String, String)> = predecessors(self.run, &def.id)
            .into_iter()
            .filter(|id| self.run.team.is_none() || id != TEAM_COORDINATOR)
            .filter_map(|id| {
                let previous = self.state_ref(&id);
                let (mut result, cut) = reports::read(self.home, &self.run.id, previous)?;
                if cut {
                    result.push_str(texts::omitted(self.lang));
                }
                if let Some(path) = &previous.cwd
                    && previous.cwd != state.cwd
                {
                    result = format!("Worktree: {path}\n{result}");
                }
                Some((self.step(&id).title.clone(), result))
            })
            .collect();
        let review: Vec<(String, String)> = def
            .send_back
            .iter()
            .map(|id| (id.clone(), self.step(id).title.clone()))
            .collect();
        let context = texts::Context {
            workflow: &self.run.template.name,
            step: &def.title,
            upstream: &upstream,
            review: &review,
        };
        if state.rounds == 0 {
            return texts::first_message(
                self.lang,
                &context,
                &def.prompt,
                self.run.task.as_deref(),
                self.run
                    .step_tasks
                    .as_ref()
                    .and_then(|notes| notes.get(&def.id))
                    .map(String::as_str),
            );
        }
        if self.has_feedback(&def.id) {
            let feedback: Vec<_> = state
                .feedback
                .iter()
                .filter(|f| self.state_ref(&f.from_step).send_back_used >= f.round)
                .map(|f| (self.step(&f.from_step), f))
                .map(|(from, f)| texts::FeedbackText {
                    from: &from.title,
                    round: f.round,
                    limit: from.send_back_limit,
                    comments: from.carry_feedback.then_some(&f.comments[..]),
                })
                .collect();
            return texts::feedback_message(self.lang, &context, &feedback);
        }
        texts::continuation_message(self.lang, &context)
    }

    fn finish(&mut self, step: &str) {
        let state = self.state(step);
        state.status = S::Done;
        for next in self.step(step).next.clone() {
            self.schedule(&next);
        }
    }

    /// `manual` says that the user decided it, also at a review whose verdict was unreadable.
    fn reject(&mut self, step: &str, groups: Vec<(String, Vec<String>)>, manual: bool) {
        let round = self.state(step).send_back_used + 1;
        self.manual = manual;
        for (target, comments) in groups {
            let feedback = &mut self.state(&target).feedback;
            feedback.retain(|f| f.from_step != step);
            feedback.push(WorkflowFeedback {
                from_step: step.into(),
                comments,
                round,
            });
        }
        self.state(step).status = S::Rejected;
        self.send_back(step);
    }

    /// Sends the work back to the steps holding feedback from `step` for its next round, or
    /// pauses when `step` has used its limit.
    fn send_back(&mut self, step: &str) {
        let used = self.state(step).send_back_used;
        let targets: Vec<String> = self
            .run
            .steps
            .iter()
            .filter(|s| {
                s.feedback
                    .iter()
                    .any(|f| f.from_step == step && f.round == used + 1)
            })
            .map(|s| s.step_id.clone())
            .collect();
        let total = self.used_limit(step);
        if total >= self.step(step).send_back_limit {
            let reason = texts::limit_reached(self.lang, total);
            return self.attention(step, WorkflowRemedy::RaiseLimit, reason);
        }
        self.record_notes(step, used + 1, &targets);
        // Every revision, including a manual return, invalidates the earlier approvals.
        if let Some(team) = &mut self.run.team {
            team.passed_reviews = 0;
            team.evidence = None;
        }
        self.state(step).send_back_used = used + 1;
        self.state(step).status = S::AwaitingFix;
        self.reset_between(&targets, step);
        for target in &targets {
            *self
                .run
                .send_backs
                .entry(format!("{step}>{target}"))
                .or_default() += 1;
            let state = self.state(target);
            state.sent_back += 1;
            if state.status == S::Done {
                state.status = S::Pending;
            }
        }
        // Preparing one specialist's next turn advances its round. Build the
        // whole batch against the completed rounds while report checks still match.
        if targets.len() > 1 && self.consensus(step) {
            for target in &targets {
                if self.state_ref(target).pending_message.is_none() {
                    let message = self.message(self.step(target));
                    self.state(target).pending_message = Some(message);
                }
            }
        }
        for target in &targets {
            self.schedule(target);
        }
    }

    /// Keeps the reasons of a send-back that goes ahead. The targets consume their feedback when
    /// they run again; the reasons stay readable here, with who gave them.
    fn record_notes(&mut self, step: &str, round: u32, targets: &[String]) {
        let manual =
            std::mem::take(&mut self.manual) || self.step(step).kind == WorkflowStepKind::Human;
        if self.run.team.is_none() {
            return;
        }
        let notes: Vec<_> = targets
            .iter()
            .map(|target| arco_proto::rpc::WorkflowSendBackNote {
                from_step: step.into(),
                to_step: target.clone(),
                round,
                comments: self
                    .state_ref(target)
                    .feedback
                    .iter()
                    .find(|f| f.from_step == step && f.round == round)
                    .map(|f| f.comments.clone())
                    .unwrap_or_default(),
                manual,
            })
            .collect();
        if let Some(team) = &mut self.run.team {
            team.send_back_notes.extend(notes);
            let excess = team.send_back_notes.len().saturating_sub(SEND_BACK_NOTES);
            team.send_back_notes.drain(..excess);
        }
    }

    /// Steps after `targets` and before `reviewer` must run again before the review does, so
    /// a merge waits for them instead of seeing their old results.
    fn reset_between(&mut self, targets: &[String], reviewer: &str) {
        let upstream = ancestors(&self.run.template.steps, reviewer);
        let mut seen: BTreeSet<String> = targets.iter().cloned().collect();
        let mut queue: VecDeque<String> = targets.iter().cloned().collect();
        while let Some(id) = queue.pop_front() {
            for next in self.step(&id).next.clone() {
                if !upstream.contains(&next) || !seen.insert(next.clone()) {
                    continue;
                }
                let state = self.state(&next);
                if state.status == S::Done {
                    state.status = S::Pending;
                }
                queue.push_back(next);
            }
        }
    }

    pub(super) fn attention(&mut self, step: &str, remedy: WorkflowRemedy, reason: String) {
        // A message whose receipt is still due may have reached the agent, whatever paused the
        // step first, as an error of the session: only a confirmed non-delivery sends it again.
        let awaiting = self
            .run
            .team
            .as_ref()
            .is_some_and(|t| t.queued.iter().any(|s| s == step))
            && self.state_ref(step).pending_message.is_some();
        let reason = if awaiting {
            self.unknown_delivery(step);
            format!("{} {reason}", texts::delivery_unknown(self.lang))
        } else {
            reason
        };
        self.state(step).status = S::NeedsAttention;
        self.run.attention.retain(|a| a.step_id != step);
        self.run.attention.push(WorkflowAttention {
            step_id: step.into(),
            reason,
            remedy,
        });
    }

    fn clear_attention(&mut self, step: &str) {
        self.run.attention.retain(|a| a.step_id != step);
    }

    fn remedy(&self, step: &str) -> Option<WorkflowRemedy> {
        self.run
            .attention
            .iter()
            .find(|a| a.step_id == step)
            .map(|a| a.remedy)
    }

    fn step(&self, id: &str) -> &WorkflowStep {
        step_of(self.run, id)
    }

    fn step_mut(&mut self, id: &str) -> &mut WorkflowStep {
        let index = self.run.template.steps.iter().position(|s| s.id == id);
        &mut self.run.template.steps[index.expect("validated step id")]
    }

    fn state_ref(&self, id: &str) -> &WorkflowStepState {
        let index = self.run.steps.iter().position(|s| s.step_id == id);
        &self.run.steps[index.expect("validated step id")]
    }

    fn state(&mut self, id: &str) -> &mut WorkflowStepState {
        let index = self.run.steps.iter().position(|s| s.step_id == id);
        &mut self.run.steps[index.expect("validated step id")]
    }
}

pub(super) fn new_state(id: &str) -> WorkflowStepState {
    WorkflowStepState {
        metrics: None,
        step_id: id.into(),
        status: S::Pending,
        thread_id: None,
        cwd: None,
        rounds: 0,
        sent_back: 0,
        send_back_used: 0,
        feedback: Vec::new(),
        pending_message: None,
        result: None,
    }
}

pub(super) fn ancestors(steps: &[WorkflowStep], id: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut pending = vec![id.to_owned()];
    while let Some(current) = pending.pop() {
        for step in steps {
            if step.next.contains(&current) && found.insert(step.id.clone()) {
                pending.push(step.id.clone());
            }
        }
    }
    found
}

pub(super) fn step_of<'r>(run: &'r WorkflowRun, id: &str) -> &'r WorkflowStep {
    let index = run.template.steps.iter().position(|s| s.id == id);
    &run.template.steps[index.expect("validated step id")]
}

pub(super) fn predecessors(run: &WorkflowRun, id: &str) -> Vec<String> {
    run.template
        .steps
        .iter()
        .filter(|s| s.next.iter().any(|n| n == id))
        .map(|s| s.id.clone())
        .collect()
}

pub(super) fn start_steps(run: &WorkflowRun) -> Vec<String> {
    if !run.template.start.is_empty() {
        return run.template.start.clone();
    }
    run.template
        .steps
        .iter()
        .filter(|s| predecessors(run, &s.id).is_empty())
        .map(|s| s.id.clone())
        .collect()
}

/// Cuts `text` to at most `bytes` bytes at a character boundary.
pub(super) fn cut(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_owned();
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
