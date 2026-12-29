use super::{
    AgentError, Core, ErrorCode, Filter, Path, ProjectAddParams, ProjectArchiveResult, Result,
    ServerEvent, THREAD_LOOKUP_LIMIT, ThreadAcknowledgeFailureParams, ThreadLookupParams,
    ThreadSetDeletedParams, ThreadStatus, ThreadSummary, ThreadUpdateParams, ThreadsListParams,
    ThreadsListResult, bad_request, files, internal, not_found, page_limit,
};

impl Core {
    /// Indexing only needs the title. A custom title must outlive the state read.
    pub(crate) fn index_title<'a>(&self, thread: &'a ThreadSummary) -> std::borrow::Cow<'a, str> {
        self.home.read_state(|state| {
            match state
                .threads
                .get(&thread.id)
                .and_then(|entry| entry.title.as_ref())
            {
                Some(title) => std::borrow::Cow::Owned(title.clone()),
                None => std::borrow::Cow::Borrowed(thread.title.as_str()),
            }
        })
    }

    pub(crate) fn overlay(&self, mut thread: ThreadSummary) -> ThreadSummary {
        self.home.read_state(|state| {
            if let Some(overlay) = state.threads.get(&thread.id) {
                if let Some(title) = &overlay.title {
                    thread.title.clone_from(title);
                }
                if let Some(archived) = overlay.archived
                    && (!archived || overlay.archived_at.is_none_or(|at| thread.updated_at <= at))
                {
                    thread.archived = archived;
                }
                if let Some(pinned) = overlay.pinned {
                    thread.pinned = pinned;
                }
                if let Some(link) = &overlay.workflow
                    && thread.parent.is_none()
                {
                    thread.parent = Some(arco_proto::ThreadParent {
                        delegated: false,
                        thread_id: crate::workflows::parent_id(&link.run),
                        call_id: Some(link.step.clone()),
                        confidence: arco_proto::LinkConfidence::Exact,
                    });
                }
            }
        });
        thread
    }

    #[cfg(test)]
    pub(crate) fn remember_created_here(&self, id: &str) {
        if let Err(error) = self.home.change_state(|state| {
            state.threads.entry(id.to_owned()).or_default().created_here = true;
        }) {
            self.home.log(&format!(
                "Could not remember {id} as created in Arco: {error}"
            ));
        }
    }

    pub(crate) fn created_here(&self, id: &str) -> bool {
        self.home.read_state(|state| {
            state
                .threads
                .get(id)
                .is_some_and(|overlay| overlay.created_here)
        })
    }

    pub(crate) fn overlay_with_live(&self, mut thread: ThreadSummary) -> ThreadSummary {
        if let Some(actor) = self.sessions.get(&thread.id) {
            actor.live_overlay_into(&mut thread);
        }
        let activity = self.child_activity(&thread);
        self.overlay_observed(thread, activity.as_ref())
    }

    pub(crate) fn thread_changed(&self, thread: ThreadSummary) {
        if self.thread_purged(&thread.id) {
            return;
        }
        match self.store.attached(&thread, &self.index_title(&thread)) {
            Ok(changes) if thread.parent.as_ref().is_some_and(|p| p.delegated) => {
                self.publish_history(changes);
                return;
            }
            Ok(_) => {}
            Err(error) => self
                .home
                .log(&format!("Could not save attached thread: {error}")),
        }
        self.publish_thread_change(thread);
    }
    pub(crate) fn publish_thread_change(&self, thread: ThreadSummary) {
        if thread.cwd.is_some() {
            self.request_project_refresh();
        }
        self.publish(ServerEvent::ThreadsUpserted {
            threads: vec![self.overlay(thread)],
        });
    }

    pub(crate) fn thread_deleted(&self, id: &str) -> bool {
        self.home
            .read_state(|state| state.threads.get(id).is_some_and(|overlay| overlay.deleted))
    }

    pub(crate) fn thread_purged(&self, id: &str) -> bool {
        self.home
            .read_state(|state| state.threads.get(id).is_some_and(|overlay| overlay.purged))
    }

    pub(crate) fn check_thread_visible(&self, id: &str) -> Result<()> {
        if self.thread_deleted(id) {
            return Err(not_found("Unknown thread"));
        }
        Ok(())
    }

    pub(crate) fn set_thread_deleted(&self, params: ThreadSetDeletedParams) -> Result<()> {
        let id = params.thread_id;
        let thread = self
            .store
            .get(&id)?
            .ok_or_else(|| not_found("Unknown thread"))?;
        if params.purge != Some(true) && params.deleted == self.thread_deleted(&id) {
            return Ok(());
        }
        let thread = self.overlay_with_live(thread);
        if params.deleted
            && matches!(
                thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            )
        {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Finish the active turn before deleting the conversation",
            ));
        }
        if params.deleted {
            self.put_child_away(&id);
        }
        self.home.change_state(|state| {
            let overlay = state.threads.entry(id.clone()).or_default();
            if overlay.purged {
                return Err(not_found("Unknown thread"));
            }
            if params.purge == Some(true) {
                *overlay = crate::home::ThreadOverlay {
                    deleted: true,
                    purged: true,
                    ..Default::default()
                };
            } else {
                overlay.deleted = params.deleted;
            }
            Ok(())
        })??;
        if params.deleted
            && let Some(thread) = self.sessions.get(&id)
        {
            thread.forget_resting_queue();
        }
        let event = if params.deleted {
            ServerEvent::ThreadsRemoved {
                thread_ids: vec![id],
            }
        } else {
            ServerEvent::ThreadsUpserted {
                threads: vec![thread],
            }
        };
        self.publish(event);
        self.request_project_refresh();
        Ok(())
    }

    pub(crate) fn update_thread(&self, params: ThreadUpdateParams) -> Result<ThreadSummary> {
        self.check_thread_visible(&params.thread_id)?;
        if params.archived == Some(true) {
            self.forget_failure(&params.thread_id)?;
        }
        let existing = self.store.get(&params.thread_id)?;
        let actor = self.sessions.get(&params.thread_id);
        if existing.is_none() && actor.is_none() {
            return Err(not_found("Unknown thread"));
        }
        let archive_changed = params.archived.is_some();
        let mut descendants = if params.archived == Some(true) {
            self.archive_descendants(&[&params.thread_id], None)?
        } else {
            Vec::new()
        };
        let title_changed = params.title.is_some();
        let current_updated_at = match (&existing, &actor) {
            (Some(thread), Some(live)) => thread.updated_at.max(live.updated_at()),
            (Some(thread), None) => thread.updated_at,
            (None, Some(live)) => live.updated_at(),
            (None, None) => 0,
        };
        self.home.change_state(|state| {
            let overlay = state.threads.entry(params.thread_id.clone()).or_default();
            if params.title.is_some() {
                overlay.title = params.title;
            }
            if let Some(archived) = params.archived {
                overlay.archived = Some(archived);
                overlay.archived_at = archived.then_some(current_updated_at);
            }
            if params.pinned.is_some() {
                overlay.pinned = params.pinned;
            }
            descendants.retain(|child| {
                let overlay = state.threads.entry(child.id.clone()).or_default();
                if overlay.deleted {
                    return false;
                }
                overlay.archived = Some(true);
                overlay.archived_at = Some(child.updated_at);
                true
            });
        })?;
        if params.archived == Some(true) {
            self.put_child_away(&params.thread_id);
        }
        if !descendants.is_empty() {
            self.archive_candidates(descendants)?;
        } else if archive_changed {
            self.request_project_refresh();
        }
        if let Some(existing) = existing.as_ref().filter(|_| title_changed) {
            self.store
                .rename(&params.thread_id, &self.index_title(existing))?;
        }
        if let Some(actor) = actor {
            return Ok(actor.overlay_changed());
        }
        let thread = self.overlay_with_live(existing.unwrap());
        self.publish(ServerEvent::ThreadsUpserted {
            threads: vec![thread.clone()],
        });
        Ok(thread)
    }

    pub(crate) fn acknowledge_failure(
        &self,
        params: ThreadAcknowledgeFailureParams,
    ) -> Result<ThreadSummary> {
        if let Some(thread) = self.sessions.get(&params.thread_id) {
            return Ok(thread.acknowledge_failure(&params.failure_id));
        }
        let (id, failure) = (&params.thread_id, &params.failure_id);
        let news = self.store.acknowledge_failure(id, failure)?;
        // The click that shows a failure also opens the conversation, which can be ready by now.
        if let Some(thread) = self.sessions.get(id) {
            return Ok(thread.acknowledge_failure(failure));
        }
        let thread = self
            .store
            .get(id)?
            .map(|thread| self.overlay_with_live(thread));
        let thread = thread.ok_or_else(|| not_found("Unknown thread"))?;
        if news {
            self.publish(ServerEvent::ThreadsUpserted {
                threads: vec![thread.clone()],
            });
        }
        Ok(thread)
    }

    pub(crate) fn archive_project_threads(
        &self,
        params: ProjectAddParams,
    ) -> Result<ProjectArchiveResult> {
        let path = Path::new(&params.path);
        if !path.is_absolute() {
            return Err(bad_request("Expected an absolute project path"));
        }
        let path = files::normalize(path);
        let cwd = path.to_string_lossy();
        let filter = Filter {
            cwd: Some(&cwd),
            ..Filter::default()
        };
        let indexed = self.store.list_attached(
            &filter,
            usize::try_from(i64::MAX).unwrap_or(usize::MAX),
            &self.overlay_json()?,
        )?;
        let mut candidates: Vec<_> = indexed
            .into_iter()
            .map(|thread| self.overlay_with_live(thread))
            .filter(|thread| {
                !thread.live
                    && matches!(thread.status, ThreadStatus::Idle | ThreadStatus::Error)
                    && !thread.archived
                    && !thread.pinned
            })
            .collect();
        let roots: Vec<_> = candidates.iter().map(|thread| thread.id.as_str()).collect();
        let children = self.archive_descendants(&roots, Some(&cwd))?;
        candidates.extend(children);
        self.archive_threads(candidates)
    }

    /// User archive actions include the whole indexed tree. The agent's
    /// archive tool stays scoped to the children it was allowed to select.
    fn archive_descendants(
        &self,
        roots: &[&str],
        project: Option<&str>,
    ) -> Result<Vec<ThreadSummary>> {
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        let mut children = Vec::new();
        for child in self.store.descendants(roots, &self.overlay_json()?)? {
            let mut child = self.overlay_with_live(child);
            if child.archived
                || project.is_some_and(|cwd| {
                    child.cwd.as_deref() != Some(cwd)
                        || child.pinned
                        || child.live
                        || !matches!(child.status, ThreadStatus::Idle | ThreadStatus::Error)
                })
            {
                continue;
            }
            if child.parent.as_ref().is_some_and(|p| p.delegated)
                && let Some(failure_id) = child.unseen_failure_id.take()
            {
                self.acknowledge_failure(ThreadAcknowledgeFailureParams {
                    thread_id: child.id.clone(),
                    failure_id,
                })?;
            }
            children.push(child);
        }
        Ok(children)
    }

    /// Archives those of these threads that are neither pinned nor archived by now.
    pub(crate) fn archive_threads(
        &self,
        candidates: Vec<ThreadSummary>,
    ) -> Result<ProjectArchiveResult> {
        if candidates.is_empty() {
            return Ok(ProjectArchiveResult {
                archived_count: 0,
                archived_thread_ids: Vec::new(),
            });
        }

        let ids = self.home.change_state(|state| {
            candidates
                .into_iter()
                .filter_map(|thread| {
                    let overlay = state.threads.entry(thread.id.clone()).or_default();
                    let currently_archived = overlay.archived == Some(true)
                        && overlay.archived_at.is_none_or(|at| thread.updated_at <= at);
                    if overlay.pinned == Some(true) || currently_archived {
                        return None;
                    }
                    overlay.archived = Some(true);
                    overlay.archived_at = Some(thread.updated_at);
                    Some(thread)
                })
                .collect::<Vec<_>>()
        })?;
        self.archive_candidates(ids)
    }

    fn archive_candidates(
        &self,
        ids: Vec<arco_proto::ThreadSummary>,
    ) -> Result<ProjectArchiveResult> {
        let archived_count = ids.len().try_into().unwrap_or(u32::MAX);
        let archived_thread_ids: Vec<String> = ids.iter().map(|thread| thread.id.clone()).collect();
        for id in &archived_thread_ids {
            self.put_child_away(id);
        }
        if archived_count != 0 {
            self.request_project_refresh();
            for threads in ids.chunks(32) {
                let mut updates = Vec::new();
                for thread in threads {
                    if let Some(actor) = self.sessions.get(&thread.id) {
                        actor.overlay_changed();
                    } else {
                        updates.push(self.overlay_with_live(thread.clone()));
                    }
                }
                if !updates.is_empty() {
                    self.publish(ServerEvent::ThreadsUpserted { threads: updates });
                }
            }
        }
        Ok(ProjectArchiveResult {
            archived_count,
            archived_thread_ids,
        })
    }

    pub(crate) fn wake_archived_thread(&self, thread_id: &str) {
        let is_archived = self.home.read_state(|state| {
            state
                .threads
                .get(thread_id)
                .is_some_and(|overlay| overlay.archived == Some(true))
        });
        if !is_archived {
            return;
        }
        let cleared = self
            .home
            .change_state(|state| {
                let Some(overlay) = state.threads.get_mut(thread_id) else {
                    return false;
                };
                if overlay.archived != Some(true) {
                    return false;
                }
                overlay.archived = None;
                overlay.archived_at = None;
                true
            })
            .unwrap_or(false);
        if !cleared {
            return;
        }
        self.request_project_refresh();
        if let Some(actor) = self.sessions.get(thread_id) {
            actor.overlay_changed();
        } else if let Ok(Some(existing)) = self.store.get(thread_id) {
            self.publish(ServerEvent::ThreadsUpserted {
                threads: vec![self.overlay_with_live(existing)],
            });
        }
    }

    pub fn threads(&self, params: ThreadsListParams) -> Result<ThreadsListResult> {
        let cursor: Option<(i64, String)> = params
            .cursor
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| bad_request("Invalid thread cursor"))?;
        let project = params.project_path.map(|path| {
            files::normalize(Path::new(&path))
                .to_string_lossy()
                .into_owned()
        });
        let limit = page_limit(params.limit, 100, 500);
        let filter = Filter {
            cwd: project.as_deref(),
            agents: params.agent_ids.as_deref(),
            sources: params.sources.as_deref(),
            parent: params.parent_id.as_deref(),
            children: params.include_children.unwrap_or(false),
            archived: params.include_archived.unwrap_or(false),
            include_internal: params.include_internal.unwrap_or(false),
            cursor,
        };
        let mut threads = self.store.list(&filter, limit + 1, &self.overlay_json()?)?;
        let next_cursor = if threads.len() > limit {
            threads.pop();
            let last = threads.last().unwrap();
            Some(serde_json::to_string(&(last.updated_at, &last.id)).map_err(internal)?)
        } else {
            None
        };
        Ok(ThreadsListResult {
            threads: threads
                .into_iter()
                .map(|thread| self.overlay_with_live(thread))
                .collect(),
            next_cursor,
        })
    }

    pub(crate) fn active_threads(&self) -> Result<ThreadsListResult> {
        let mut ids = self.sessions.active_ids();
        // A failure is still news once its session is gone. A summary that cannot be read must not
        // hide what works.
        ids.extend(self.store.unseen_failures().unwrap_or_default());
        let threads = self
            .store
            .lookup_catalog(&ids)?
            .into_iter()
            .filter(|thread| !self.thread_deleted(&thread.id))
            // Overlay first: it adds the workflow run as parent of step sessions.
            .map(|thread| self.overlay_with_live(thread))
            // A child that failed is news for its parent, unless the user has to see to it.
            .filter(|thread| {
                thread.parent.is_none()
                    || thread.status == ThreadStatus::Running
                    || crate::sessions::needs_user(thread)
            })
            .filter(crate::sessions::is_active_summary)
            .collect();
        Ok(ThreadsListResult {
            threads,
            next_cursor: None,
        })
    }

    pub(crate) fn lookup_threads(&self, params: ThreadLookupParams) -> Result<ThreadsListResult> {
        if params.thread_ids.len() > THREAD_LOOKUP_LIMIT {
            return Err(bad_request("Too many thread IDs in one lookup"));
        }
        let threads = self
            .store
            .lookup_catalog(&params.thread_ids)?
            .into_iter()
            .filter(|thread| !self.thread_deleted(&thread.id))
            .map(|thread| self.overlay_with_live(thread))
            .collect();
        Ok(ThreadsListResult {
            threads,
            next_cursor: None,
        })
    }

    /// What the lists, the projects and the search of the index take from the overlays.
    pub(crate) fn overlay_json(&self) -> Result<String> {
        self.home
            .read_state(crate::home::State::listed_threads)
            .map_err(internal)
    }
}
