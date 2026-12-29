//! One waiter per dispatched workflow turn. No global session event subscriber.
use super::*;
use crate::sessions::Thread;
use arco_proto::{ThreadStatus, rpc::WorkflowRemedy};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Notify;

#[derive(Default)]
pub(super) struct Job {
    cancelled: Arc<AtomicBool>,
    wake: Arc<Notify>,
}

impl Job {
    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.wake.notify_one();
    }
}

type Key = (String, String);

enum Update {
    Started(String),
    Sent,
    Status(ThreadStatus),
    Idle,
    Completed(String),
    Failed(AgentError),
}

impl Core {
    pub(super) fn launch(self: &Arc<Self>, book: &mut Book, run: &str, effect: Effect) {
        let step = match &effect {
            Effect::Start { step, .. } | Effect::Send { step, .. } => step,
        };
        let key = (run.to_owned(), step.clone());
        let job = Arc::new(Job::default());
        book.jobs.insert(key.clone(), job.clone());
        let core = self.clone();
        tokio::spawn(async move {
            core.drive_step(&key, &job, effect).await;
            let mut book = core.workflows.book.lock().unwrap();
            if book
                .jobs
                .get(&key)
                .is_some_and(|old| Arc::ptr_eq(old, &job))
            {
                book.jobs.remove(&key);
                core.workflows.stopped.notify_all();
            }
        });
    }

    async fn deliver(
        self: &Arc<Self>,
        job: &Job,
        effect: Effect,
    ) -> Result<(Arc<Thread>, usize, Update)> {
        match effect {
            Effect::Start {
                agent,
                cwd,
                mut options,
                text,
                ..
            } => {
                self.workflow_access(&agent, &cwd, &mut options).await?;
                if job.cancelled() {
                    return Err(bad_request("Step stopped"));
                }
                // A step is over with its turn. A child that it did not wait for would start another.
                options
                    .entry(arco_proto::CHILD_SESSIONS_OPTION.into())
                    .or_insert_with(|| "disabled".into());
                let params = ThreadStartParams {
                    parent_id: None,
                    agent_id: agent,
                    cwd,
                    options,
                    content: vec![ContentBlock::Text { text }],
                    client_message_id: None,
                    recover_only: None,
                };
                let (summary, actor) = self
                    .start_session_for(params, false, Some(&job.wake))
                    .await?;
                Ok((actor, 0, Update::Started(summary.id)))
            }
            Effect::Send { thread, text, .. } => {
                let actor = self.thread(&thread).await?;
                if job.cancelled.load(Ordering::Acquire) {
                    return Err(bad_request("Step stopped"));
                }
                let first = actor.send_workflow(text, &job.cancelled, &job.wake).await?;
                Ok((actor, first, Update::Sent))
            }
        }
    }

    async fn drive_step(self: &Arc<Self>, key: &Key, job: &Arc<Job>, effect: Effect) {
        if job.cancelled.load(Ordering::Acquire) {
            return;
        }
        let (actor, first, initial) = match self.deliver(job, effect).await {
            Ok(v) => v,
            Err(e) => {
                self.record(key, Update::Failed(e)).await;
                return;
            }
        };
        actor.watch_workflow_stop(first, &job.cancelled);
        if self.record(key, initial).await {
            let mut last = ThreadStatus::Running;
            let mut idle_since = None;
            while !job.cancelled.load(Ordering::Acquire) {
                let (status, answer) = actor.workflow_progress(first, &job.wake);
                if let Some(answer) = answer {
                    if self.record(key, Update::Completed(answer)).await {
                        return;
                    }
                    break;
                }
                if status == ThreadStatus::Idle {
                    let deadline =
                        *idle_since.get_or_insert_with(|| tokio::time::Instant::now() + IDLE_CHECK);
                    if tokio::time::Instant::now() >= deadline {
                        if self.record(key, Update::Idle).await {
                            return;
                        }
                        break;
                    }
                    let _ = tokio::time::timeout_at(deadline, job.wake.notified()).await;
                    continue;
                }
                idle_since = None;
                if status != last {
                    if !self.record(key, Update::Status(status)).await {
                        break;
                    }
                    if status == ThreadStatus::Error {
                        return;
                    }
                    last = status;
                }
                job.wake.notified().await;
            }
        }
        // A stop may win while the provider is starting and no thread ID exists yet.
        if let Err(error) = actor.interrupt_workflow(first).await {
            self.home.log(&format!(
                "Could not stop a workflow step: {}",
                error.message
            ));
            let core = self.clone();
            let (run, step) = key.clone();
            let _ = tokio::task::spawn_blocking(move || {
                core.apply(&run, |m| {
                    m.attention(
                        &step,
                        WorkflowRemedy::Continue,
                        format!("Interrupt failed: {}", error.message),
                    );
                    Ok(())
                })
            })
            .await;
        } else {
            let _ = tokio::time::timeout(IDLE_CHECK, async {
                while actor.workflow_cursor().is_err() {
                    actor.workflow_progress(first, &job.wake);
                    if actor.workflow_cursor().is_ok() {
                        break;
                    }
                    job.wake.notified().await;
                }
            })
            .await;
        }
    }

    async fn record(self: &Arc<Self>, key: &Key, update: Update) -> bool {
        let core = self.clone();
        let key = key.clone();
        tokio::task::spawn_blocking(move || {
            let linked = match &update {
                Update::Started(id) => core.link_step(&key.0, &key.1, id),
                _ => Ok(()),
            };
            let mut book = core.workflows.book.lock().unwrap();
            if book
                .jobs
                .get(&key)
                .is_none_or(|job| job.cancelled.load(Ordering::Acquire))
            {
                // A slow start can return after stopStep. Keep the ID for resume and archive,
                // but never turn the stopped step back into a running one.
                if let Update::Started(id) = update
                    && let Ok(mut run) = core.read_run(&book, &key.0)
                    && let Some(step) = run.steps.iter_mut().find(|s| s.step_id == key.1)
                    && step.thread_id.is_none()
                {
                    step.thread_id = Some(id);
                    if let Err(e) = core.commit_run(&mut book, run.clone(), Vec::new()) {
                        // Without a file that names the session, only memory keeps Continue from
                        // starting a second one.
                        book.runs.insert(run.id.clone(), run);
                        core.home.log(&format!(
                            "Could not record a stopped session: {}",
                            e.message
                        ));
                    }
                }
                return false;
            }
            let Some(mut run) = book.runs.get(&key.0).cloned() else {
                return false;
            };
            let step = &key.1;
            let started = match &update {
                Update::Started(id) => Some(id.clone()),
                _ => None,
            };
            // The session has the message, or may have it. It never goes out again by itself.
            let spent = match &update {
                Update::Started(_) | Update::Sent => true,
                Update::Failed(e) => !crate::conversation::proven_rejection(e.code),
                _ => false,
            };
            let mut m = Machine::new(&mut run, core.interface_language());
            let terminal = !matches!(
                update,
                Update::Started(_)
                    | Update::Sent
                    | Update::Status(ThreadStatus::Running | ThreadStatus::AwaitingInput)
            );
            match update {
                Update::Started(id) => m.started(step, id),
                Update::Sent => m.sent(step),
                Update::Status(status) => {
                    m.status(step, status);
                }
                Update::Idle => {
                    let rounds = m
                        .run
                        .steps
                        .iter()
                        .find(|s| s.step_id == *step)
                        .map_or(0, |s| s.rounds);
                    m.idle_timeout(step, rounds);
                }
                Update::Completed(answer) => m.completed(step, &answer),
                Update::Failed(e) => {
                    if spent && let Some(s) = m.run.steps.iter_mut().find(|s| s.step_id == *step) {
                        s.pending_message = None;
                    }
                    m.delivery_failed(step, &e.message);
                }
            }
            if terminal {
                book.jobs.remove(&key);
            }
            m.refresh();
            let effects = m.effects;
            if let Err(e) = linked.and_then(|_| core.commit_run(&mut book, run, effects)) {
                core.home
                    .log(&format!("Workflow could not save progress: {}", e.message));
                core.pause_unsaved(&mut book, &key, started, spent, &e.message);
                return false;
            }
            true
        })
        .await
        .unwrap_or(false)
    }

    /// Pauses a step whose progress was not saved. The transition is dropped and nothing after it
    /// starts, but what the session already took stays known: Continue goes on in that session
    /// instead of delivering the same work again.
    fn pause_unsaved(
        self: &Arc<Self>,
        book: &mut Book,
        key: &Key,
        started: Option<String>,
        spent: bool,
        error: &str,
    ) {
        let Some(mut run) = book.runs.get(&key.0).cloned() else {
            return;
        };
        if let Some(step) = run.steps.iter_mut().find(|s| s.step_id == key.1) {
            if started.is_some() {
                step.thread_id = started;
            }
            if spent {
                step.pending_message = None;
            }
        }
        let mut m = Machine::new(&mut run, self.interface_language());
        m.attention(
            &key.1,
            WorkflowRemedy::Continue,
            format!("Could not save progress: {error}"),
        );
        m.refresh();
        // Continue waits until the driver has let go of the session.
        if let Some(job) = book.jobs.get(key) {
            job.cancel();
        }
        // The file can take this although the step before it failed, as when only the link of the
        // session was not saved. Otherwise the run stays in memory, also without an active step.
        if self.commit_run(book, run.clone(), Vec::new()).is_err() {
            run.updated_at = now().max(run.updated_at.saturating_add(1));
            book.runs.insert(run.id.clone(), run.clone());
            self.publish(ServerEvent::WorkflowUpdated { run });
        }
    }
}
