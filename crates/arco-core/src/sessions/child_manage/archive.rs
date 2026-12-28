//! Puts children away for the agent that started them. It uses the archive of the user, so their
//! history stays, the row in the parent still opens them and a message brings them back.
use super::super::{Arc, Core, Result, ThreadStatus, ThreadSummary, internal};
use super::Child;
use arco_proto::rpc::{ThreadAcknowledgeFailureParams, ThreadLookupParams};
use serde_json::{Value, json};

/// What became of the children that a call named.
#[derive(Default)]
pub(in crate::sessions) struct Archived {
    done: Vec<String>,
    /// With the reason why they stay.
    kept: Vec<(String, String)>,
}

impl Archived {
    pub(super) fn report(&self) -> Value {
        let mut report = json!({"archived": self.done});
        if !self.kept.is_empty() {
            let kept = self.kept.iter();
            report["skipped"] = kept
                .map(|(id, why)| json!({"id": id, "reason": why}))
                .collect();
        }
        report
    }
}

impl Child {
    /// Why this child must not be put away now, if it must not.
    pub(super) fn stays(&self, core: &Core) -> Option<String> {
        match self.summary.status {
            ThreadStatus::Running => return Some("It is still working".into()),
            ThreadStatus::AwaitingInput => {
                return Some("It waits for an answer of the user".into());
            }
            ThreadStatus::Idle | ThreadStatus::Error => {}
        }
        if let Some(thread) = &self.thread {
            let (from_parent, from_user, agents) = {
                let state = thread.state.lock().unwrap();
                let (from_parent, from_user) = state.undelivered();
                (from_parent, from_user, state.working_children().len())
            };
            if from_parent > 0 {
                return Some("Your message has not reached it yet".into());
            }
            if from_user > 0 {
                return Some("The user has a message waiting there".into());
            }
            if agents > 0 {
                return Some(format!("{agents} agents that it started still work"));
            }
            let background = thread.background();
            if background.any() {
                let count = background.count.map_or("Some".into(), |n| n.to_string());
                return Some(format!(
                    "{count} background processes of it still run. arco_stop_child can end them"
                ));
            }
        }
        if self.summary.pinned {
            return Some("The user pinned it".into());
        }
        if self.for_parent(
            core,
            |state| state.family.taken_up,
            |record| record.taken_up,
        ) {
            return Some("The user went on with it after its last turn for you".into());
        }
        None
    }
}

impl Core {
    /// Archives these children of a conversation, and says of each other one why it stays.
    pub(super) async fn archive_children(
        self: &Arc<Self>,
        parent: &str,
        mut ids: Vec<String>,
    ) -> Result<Archived> {
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        let children = self.children_of(parent).await?;
        let mut result = Archived::default();
        let mut chosen = Vec::new();
        let mut locks = Vec::new();
        for id in ids {
            let Some(child) = children.iter().find(|child| child.summary.id == id) else {
                let why = "This conversation did not start it, or the user deleted it";
                result.kept.push((id, why.into()));
                continue;
            };
            if child.summary.archived {
                result.done.push(id);
                continue;
            }
            // Nobody writes to it between this look and the change.
            let lock = child.thread.as_ref().map(|t| t.operations.try_lock());
            let lock = match lock.transpose() {
                Ok(lock) => lock,
                Err(_) => {
                    let why = "Something is being sent to it right now";
                    result.kept.push((id, why.into()));
                    continue;
                }
            };
            match child.stays(self) {
                Some(why) => result.kept.push((id, why)),
                None => {
                    locks.push(lock);
                    chosen.push(child.summary.clone());
                }
            }
        }
        if !chosen.is_empty() {
            let core = self.clone();
            let archived = tokio::task::spawn_blocking(move || {
                for child in &mut chosen {
                    core.forget_failure(&child.id)?;
                    child.unseen_failure_id = None;
                }
                core.archive_threads(chosen)
            });
            let archived = archived.await.map_err(internal)??;
            result.done.extend(archived.archived_thread_ids);
        }
        Ok(result)
    }

    /// Archives every child whose replies its parent has read, except for these.
    pub(super) async fn archive_read_children(
        self: &Arc<Self>,
        parent: &str,
        mut ids: Vec<String>,
        except: &[String],
    ) -> Result<Archived> {
        let children = self.children_of(parent).await?;
        let mut unread = Vec::new();
        for child in &children {
            let id = &child.summary.id;
            if child.summary.archived || except.contains(id) || ids.contains(id) {
                continue;
            }
            if child.works() || !child.has_unread(self) {
                ids.push(id.clone());
            } else {
                unread.push((id.clone(), "You have not read its reply".to_owned()));
            }
        }
        let mut result = self.archive_children(parent, ids).await?;
        result.kept.extend(unread);
        Ok(result)
    }

    /// A child that is put away reminds nobody of a failure any more, also once it is back. It still
    /// says how it ended.
    pub(crate) fn forget_failure(&self, id: &str) -> Result<()> {
        let thread_ids = vec![id.to_owned()];
        let found = self.lookup_threads(ThreadLookupParams { thread_ids })?;
        let child = found.threads.into_iter().find(|thread| {
            let parent = thread.parent.as_ref();
            parent.is_some_and(|parent| parent.delegated)
        });
        if let Some(failure_id) = child.and_then(|child| child.unseen_failure_id) {
            self.acknowledge_failure(ThreadAcknowledgeFailureParams {
                thread_id: id.to_owned(),
                failure_id,
            })?;
        }
        Ok(())
    }

    /// Lists a child again that its parent goes on with.
    pub(super) async fn bring_back(self: &Arc<Self>, id: String) -> Result<()> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.wake_archived_thread(&id))
            .await
            .map_err(internal)
    }
}

/// How a child is named where several are listed for its parent.
pub(super) fn named(thread: &ThreadSummary) -> String {
    let title = thread.title.lines().next().unwrap_or_default();
    let title: String = title.chars().take(80).collect();
    format!("{} \"{title}\"", thread.id)
}
