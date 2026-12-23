use super::*;

impl ClaudeAgent {
    pub fn new(executable: impl Into<PathBuf>, projects: impl Into<PathBuf>) -> Self {
        Self::from_spec(Some(SpawnSpec::new(executable)), projects)
    }

    pub fn from_spec(spec: Option<SpawnSpec>, projects: impl Into<PathBuf>) -> Self {
        Self {
            id: "claude".into(),
            name: "Claude Code".into(),
            spec,
            projects: projects.into(),
            sessions: Mutex::default(),
            prepared: Mutex::default(),
            catalogue: Mutex::default(),
            history: Arc::default(),
            views: Default::default(),
            index_reads: Arc::default(),
        }
    }

    /// Another agent beside the default one, with a sign-in and conversations in `folder`.
    pub fn with_account(mut self, id: String, name: String, folder: &Path) -> Self {
        self.id = id;
        self.name = name;
        self.projects = folder.join("projects");
        if let Some(spec) = &mut self.spec {
            // Windows ignores case in environment keys. Never let an alias select another folder.
            let variable = "CLAUDE_CONFIG_DIR";
            spec.env
                .retain(|key, _| !key.eq_ignore_ascii_case(variable));
            spec.env.insert(variable.into(), folder.into());
        }
        self
    }

    pub(super) fn folder(&self) -> Option<String> {
        let folder = self.projects.parent().filter(|path| path.is_absolute())?;
        Some(folder.display().to_string())
    }

    pub(super) fn spawn_spec(&self) -> Result<&SpawnSpec> {
        self.spec.as_ref().ok_or_else(|| {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                "Claude Code executable not found",
            )
        })
    }

    pub(super) async fn launch(
        &self,
        id: String,
        cwd: Option<PathBuf>,
        mode: LaunchMode,
        choices: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<ClaudeSession>> {
        let session =
            ClaudeSession::launch(self.spawn_spec()?.clone(), id, cwd, mode, choices, sink).await?;
        {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|session| session.strong_count() > 0);
            sessions.push(Arc::downgrade(&session));
        }
        if let Err(error) = session.initialize().await {
            session.detach().await;
            return Err(error);
        }
        Ok(session)
    }

    pub(super) async fn resume(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        options: BTreeMap<String, String>,
        sink: EventSink,
    ) -> Result<Arc<ClaudeSession>> {
        history::validate_id(native_id)?;
        let root = self.projects.clone();
        let id = native_id.to_owned();
        let stored = disk(move || history::original_cwd(&root, &id)).await?;
        let cwd = stored
            .or_else(|| cwd.map(Path::to_path_buf))
            .ok_or_else(|| {
                AgentError::new(
                    ErrorCode::NotResumable,
                    "Claude session has no known working directory",
                )
            })?;
        self.launch(
            native_id.to_owned(),
            Some(cwd),
            LaunchMode::Resume,
            options,
            sink,
        )
        .await
    }

    pub(super) async fn probe(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<(Value, AgentOptions)> {
        let (sink, _events) = tokio::sync::mpsc::unbounded_channel();
        let mut spec = self.spawn_spec()?.clone();
        if !spec
            .args
            .iter()
            .any(|arg| arg == "--no-session-persistence")
        {
            spec.args.push("--no-session-persistence".into());
        }
        let session = ClaudeSession::launch(
            spec,
            uuid()?,
            cwd.map(Path::to_path_buf),
            LaunchMode::New,
            BTreeMap::new(),
            sink,
        )
        .await?;
        if let Err(error) = session.initialize().await {
            session.detach().await;
            return Err(error);
        }
        let metadata = session.metadata(selected);
        if let Some(cwd) = cwd {
            *self.catalogue.lock().unwrap() =
                Some((Instant::now(), cwd.to_owned(), session.catalogue()));
        }
        session.detach().await;
        Ok(metadata)
    }
}
