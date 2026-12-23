use super::{
    BTreeMap, Core, HashMap, HashSet, Path, Project, ProjectAddParams, ProjectUpdateParams, Result,
    SearchParams, SearchResult, SearchScope, ServerEvent, ThreadParent, ThreadSummary, bad_request,
    files, not_found, page_limit, project_at,
};

impl Core {
    pub fn search(&self, params: SearchParams) -> Result<SearchResult> {
        self.search_threads(params, None, None)
    }

    pub fn search_threads(
        &self,
        params: SearchParams,
        agent: Option<&str>,
        parent: Option<&str>,
    ) -> Result<SearchResult> {
        self.search_visible(params, agent, parent, false)
    }

    pub(crate) fn search_visible(
        &self,
        params: SearchParams,
        agent: Option<&str>,
        parent: Option<&str>,
        remote: bool,
    ) -> Result<SearchResult> {
        // Filter before the page limit so a private hit cannot end scrolling early.
        let check_private = remote && self.home.read_state(|state| !state.provisional.is_empty());
        let hidden: HashSet<_> = if params.include_hidden.unwrap_or(false) {
            HashSet::new()
        } else {
            self.home.read_state(|state| {
                state
                    .projects
                    .iter()
                    .filter(|(_, project)| project.hidden)
                    .map(|(path, _)| files::normalize(Path::new(path)))
                    .collect()
            })
        };
        let mut project_visibility = HashMap::new();
        let mut hits = self.store.search(
            params.query.trim(),
            page_limit(params.limit, 50, 500),
            &self.overlay_json()?,
            SearchScope {
                titles_only: params.titles_only.unwrap_or(false),
                interactive: params.interactive.unwrap_or(false),
                post_filter: check_private || !hidden.is_empty(),
                agent,
                parent,
                include_internal: params.include_internal.unwrap_or(false),
            },
            |thread| {
                if check_private && self.private_summary(thread) {
                    return false;
                }
                hidden.is_empty()
                    || thread.cwd.as_ref().is_none_or(|cwd| {
                        *project_visibility
                            .entry(cwd.clone())
                            .or_insert_with(|| !hidden.contains(&files::normalize(Path::new(cwd))))
                    })
            },
        )?;
        for hit in &mut hits {
            hit.thread = self.overlay_with_live(hit.thread.clone());
        }
        Ok(SearchResult { hits })
    }

    pub fn indexed_thread(&self, id: &str) -> Result<Option<ThreadSummary>> {
        if self.thread_deleted(id) {
            return Ok(None);
        }
        Ok(self
            .store
            .get(id)?
            .map(|thread| self.overlay_with_live(thread)))
    }

    pub fn links(&self) -> Result<Vec<(String, ThreadParent)>> {
        self.store.links()
    }

    pub(crate) fn projects(&self) -> Result<Vec<Project>> {
        let mut projects = BTreeMap::new();
        for activity in self.store.projects(&self.overlay_json()?)? {
            let mut project = project_at(activity.path.clone());
            project.thread_count = activity.thread_count;
            project.last_activity_at = Some(activity.last_activity_at);
            project.root_thread_count = activity.root_thread_count;
            project.last_root_activity_at = activity.last_root_activity_at;
            projects.insert(activity.path, project);
        }
        self.home.read_state(|state| {
            for (path, overlay) in &state.projects {
                if overlay.added || overlay.hidden {
                    projects
                        .entry(path.clone())
                        .or_insert_with(|| project_at(path.clone()));
                }
                if let Some(project) = projects.get_mut(path) {
                    if let Some(name) = &overlay.name {
                        project.name.clone_from(name);
                    }
                    project.pinned = overlay.pinned;
                    project.hidden = overlay.hidden;
                    project.added = overlay.added;
                }
            }
        });
        let mut projects: Vec<_> = projects.into_values().collect();
        projects.sort_by(|left, right| {
            right
                .exists
                .cmp(&left.exists)
                .then_with(|| right.pinned.cmp(&left.pinned))
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.path.cmp(&right.path))
        });
        Ok(projects)
    }

    pub(crate) fn add_project(&self, params: ProjectAddParams) -> Result<Project> {
        let mut path = files::directory(Path::new(&params.path))?;
        if let Some(name) = &params.create {
            path = files::new_folder(&path, name)?;
            match std::fs::create_dir(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err(bad_request(format!("Could not create the folder: {error}")));
                }
                _ => path = files::directory(&path)?,
            }
        }
        let path = path.to_string_lossy().into_owned();
        self.home.change_state(|state| {
            let overlay = state.projects.entry(path.clone()).or_default();
            overlay.added = true;
            overlay.hidden = false;
        })?;
        self.project_changed(&path)
    }

    pub(crate) fn remove_project(&self, params: ProjectAddParams) -> Result<()> {
        let path = files::normalize(Path::new(&params.path))
            .to_string_lossy()
            .into_owned();
        let project = self
            .projects()?
            .into_iter()
            .find(|project| project.path == path)
            .ok_or_else(|| not_found("Unknown project"))?;
        if project.thread_count > 0 {
            return Err(bad_request(
                "Sessions still point at this folder, so it stays listed. Hide it instead.",
            ));
        }
        let removed = self.home.change_state(|state| {
            if state
                .projects
                .get(&path)
                .is_some_and(|overlay| overlay.added)
            {
                state.projects.remove(&path);
                true
            } else {
                false
            }
        })?;
        if !removed {
            return Err(bad_request("Only manually added projects can be removed"));
        }
        self.publish_projects();
        Ok(())
    }

    pub(crate) fn update_project(&self, params: ProjectUpdateParams) -> Result<Project> {
        let path = files::normalize(Path::new(&params.path))
            .to_string_lossy()
            .into_owned();
        if !self.projects()?.iter().any(|project| project.path == path) {
            return Err(not_found("Unknown project"));
        }
        self.home.change_state(|state| {
            let overlay = state.projects.entry(path.clone()).or_default();
            if params.name.is_some() {
                overlay.name = params.name;
            }
            if let Some(pinned) = params.pinned {
                overlay.pinned = pinned;
            }
            if let Some(hidden) = params.hidden {
                overlay.hidden = hidden;
            }
        })?;
        self.project_changed(&path)
    }

    fn project_changed(&self, path: &str) -> Result<Project> {
        let projects = self.projects()?;
        let project = projects
            .iter()
            .find(|project| project.path == path)
            .cloned()
            .ok_or_else(|| not_found("Unknown project"))?;
        self.publish(ServerEvent::ProjectsUpdated { projects });
        Ok(project)
    }

    pub(crate) fn publish_projects(&self) {
        match self.projects() {
            Ok(projects) => self.publish(ServerEvent::ProjectsUpdated { projects }),
            Err(error) => self.home.log(&format!("Could not list projects: {error}")),
        }
    }
}
