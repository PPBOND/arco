//! The run state machine. Every change to a run goes through [`Machine`], which edits the
//! run and lists the session actions to perform. It does no I/O, so tests drive it directly.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use arco_agent_api::Result;
use arco_proto::rpc::{
    WorkflowAttention, WorkflowDecision, WorkflowFeedback, WorkflowRemedy, WorkflowRun,
    WorkflowRunStatus, WorkflowStep, WorkflowStepKind, WorkflowStepState, WorkflowStepStatus,
};

use super::texts::{self, Lang, Verdict};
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
    },
    Send {
        step: String,
        thread: String,
        text: String,
    },
}

/// Results longer than this are cut before they are stored and passed on.
const RESULT_BYTES: usize = 4096;

pub(super) struct Machine<'a> {
    pub(super) run: &'a mut WorkflowRun,
    lang: Lang,
    pub(super) effects: Vec<Effect>,
}

use WorkflowStepStatus as S;

impl<'a> Machine<'a> {
    pub(super) fn new(run: &'a mut WorkflowRun, lang: Lang) -> Self {
        Self {
            run,
            lang,
            effects: Vec::new(),
        }
    }

    pub(super) fn begin(&mut self) {
        for id in start_steps(self.run) {
            self.schedule(&id);
        }
    }

    pub(super) fn started(&mut self, step: &str, thread: String) {
        let state = self.state(step);
        if state.status != S::Queued {
            return;
        }
        state.thread_id = Some(thread);
        state.status = S::Running;
        state.pending_message = None;
    }

    pub(super) fn sent(&mut self, step: &str) {
        let state = self.state(step);
        if state.status == S::Queued {
            state.status = S::Running;
            state.pending_message = None;
        }
    }

    /// Starting or writing to the step's session failed.
    pub(super) fn delivery_failed(&mut self, step: &str, error: &str) {
        if self.state(step).status == S::Queued {
            let reason = texts::delivery_failed(self.lang, error);
            self.attention(step, WorkflowRemedy::Continue, reason);
        }
    }

    /// The step's session finished a turn normally with `answer` as its last message.
    pub(super) fn completed(&mut self, step: &str, answer: &str) {
        let state = self.state(step);
        if !matches!(state.status, S::Queued | S::Running | S::AwaitingInput) {
            // A chat the user continued after the step was done, or a stopped step.
            return;
        }
        state.result = Some(cut(answer, RESULT_BYTES));
        state.pending_message = None;
        if self.has_feedback(step) {
            self.state(step).status = S::Pending;
            return self.schedule(step);
        }
        let targets = self.step(step).send_back.clone();
        if targets.is_empty() {
            return self.finish(step);
        }
        match texts::parse_verdict(answer, &targets) {
            Verdict::Pass => self.finish(step),
            Verdict::Fail(groups) => self.reject(step, groups),
            Verdict::Unreadable => {
                let reason = texts::unreadable_verdict(self.lang);
                self.attention(step, WorkflowRemedy::Decide, reason);
            }
        }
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

    pub(super) fn decide(
        &mut self,
        step: &str,
        decision: WorkflowDecision,
        note: Option<&str>,
    ) -> Result<()> {
        self.check_step(step)?;
        let status = self.state_ref(step).status;
        let deciding = status == S::AwaitingDecision
            || (status == S::NeedsAttention && self.remedy(step) == Some(WorkflowRemedy::Decide));
        if !deciding {
            return Err(bad_request("This step is not waiting for a decision"));
        }
        let targets = match decision {
            WorkflowDecision::Approve => {
                self.clear_attention(step);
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
        self.clear_attention(step);
        let comment = note
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map_or_else(|| texts::sent_back_by_hand(self.lang), str::to_owned);
        let groups = targets.into_iter().map(|t| (t, vec![comment.clone()]));
        self.reject(step, groups.collect());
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
        let used = self.state(step).send_back_used;
        if limit < used {
            return Err(bad_request(
                "The limit cannot be lower than the send-backs already used",
            ));
        }
        self.step_mut(step).send_back_limit = limit;
        if self.remedy(step) == Some(WorkflowRemedy::RaiseLimit) && limit > used {
            self.clear_attention(step);
            self.send_back(step);
        }
        Ok(())
    }

    /// Acts on a paused step the way its remedy says.
    pub(super) fn resume(&mut self, step: &str) -> Result<()> {
        self.check_step(step)?;
        match self.remedy(step) {
            Some(WorkflowRemedy::RaiseLimit) => {
                let limit = self.state(step).send_back_used + 1;
                self.set_limit(step, limit)
            }
            Some(WorkflowRemedy::Continue) => {
                self.clear_attention(step);
                self.continue_step(step);
                Ok(())
            }
            Some(WorkflowRemedy::Decide) => Err(bad_request("Approve or send back this step")),
            None => Err(bad_request("This step is not paused")),
        }
    }

    pub(super) fn stop_step(&mut self, step: &str) -> Result<()> {
        self.check_step(step)?;
        let state = self.state(step);
        if !matches!(state.status, S::Queued | S::Running | S::AwaitingInput) {
            return Err(bad_request("This step is not running"));
        }
        state.pending_message = None;
        let reason = texts::stopped_by_user(self.lang);
        self.attention(step, WorkflowRemedy::Continue, reason);
        Ok(())
    }

    pub(super) fn stop(&mut self) {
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
        self.effects.push(Effect::Send {
            step: step.into(),
            thread,
            text,
        });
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
        let def = self.step(step).clone();
        if def.kind == WorkflowStepKind::Human {
            self.consume_feedback(step);
            self.state(step).status = S::AwaitingDecision;
            return;
        }
        let text = self.message(&def);
        self.consume_feedback(step);
        let cwd = self
            .state(step)
            .cwd
            .clone()
            .unwrap_or_else(|| self.run.cwd.clone());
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
                }
            }
            None => Effect::Start {
                step: def.id,
                agent: def.agent_id.unwrap_or_default(),
                cwd,
                options: def.options,
                text,
            },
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

    /// The labelled message for the step's next round.
    fn message(&self, def: &WorkflowStep) -> String {
        let state = self.state_ref(&def.id);
        let upstream: Vec<(String, String)> = predecessors(self.run, &def.id)
            .into_iter()
            .filter_map(|id| {
                let previous = self.state_ref(&id);
                let mut result = previous.result.clone()?;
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

    fn reject(&mut self, step: &str, groups: Vec<(String, Vec<String>)>) {
        let round = self.state(step).send_back_used + 1;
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
        if used >= self.step(step).send_back_limit {
            let reason = texts::limit_reached(self.lang, used);
            return self.attention(step, WorkflowRemedy::RaiseLimit, reason);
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
        for target in &targets {
            self.schedule(target);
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
