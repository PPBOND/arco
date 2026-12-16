use super::{
    Agent, Arc, Core, Duration, EventKind, HashSet, Instant, JoinSet, Ordering, RecursiveMode,
    Registry, Step, Synced, WatchInput, WatchState, Watcher, file_name, mpsc, relevant, time,
};

struct HistoryWatcher {
    paths: Vec<std::path::PathBuf>,
    watcher: Option<notify::RecommendedWatcher>,
    watched: HashSet<std::path::PathBuf>,
    changed: mpsc::Receiver<()>,
    disk_store: bool,
}

impl HistoryWatcher {
    fn new(registry: &Registry, agent: &dyn Agent) -> Self {
        let id = agent.id();
        let paths = registry.history_paths.get(id).cloned().unwrap_or_default();
        let sessions = agent.session_watch();
        let disk_store = !paths.is_empty() || (id == "devin" && sessions.is_some());
        let mut watch_paths: Vec<_> = if id == "deepseek" {
            paths
                .iter()
                .flat_map(|root| [root.join("sessions"), root.join("storages")])
                .collect()
        } else {
            paths
        };
        watch_paths.extend(
            sessions
                .iter()
                .flat_map(|watch| watch.paths.iter().cloned()),
        );
        let (wake, changed) = mpsc::channel(1);
        let agent_id = id.to_owned();
        let session_file = sessions.as_ref().map(|watch| watch.relevant);
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_err()
                || event.is_ok_and(|event| {
                    !matches!(event.kind, EventKind::Access(_))
                        && event.paths.iter().any(|path| {
                            (disk_store && relevant(&agent_id, path))
                                || session_file.is_some_and(|relevant| {
                                    file_name(path).is_some_and(|name| {
                                        !name.ends_with("-shm") && relevant(name)
                                    })
                                })
                        })
                })
            {
                let _ = wake.try_send(());
            }
        })
        .ok();
        Self {
            paths: watch_paths,
            watcher,
            watched: HashSet::new(),
            changed,
            disk_store,
        }
    }

    fn refresh(&mut self) {
        if let Some(watcher) = &mut self.watcher {
            for path in &self.paths {
                if !path.exists() && self.watched.remove(path) {
                    let _ = watcher.unwatch(path);
                }
                if !self.watched.contains(path)
                    && watcher.watch(path, RecursiveMode::Recursive).is_ok()
                {
                    self.watched.insert(path.clone());
                }
            }
        }
    }
}

impl Core {
    pub(crate) async fn history_worker(self: Arc<Self>) {
        let mut workers = JoinSet::new();
        workers.spawn(self.clone().live_index_worker());
        let mut changed = self.registry_changed.subscribe();
        loop {
            let registry = self.registry();
            let mut jobs = JoinSet::new();
            for agent in registry.all().cloned() {
                let core = self.clone();
                let registry = registry.clone();
                jobs.spawn(async move { core.watch_agent(&registry, agent).await });
            }
            loop {
                tokio::select! {
                    _ = changed.changed() => break,
                    Some(job) = jobs.join_next(), if !jobs.is_empty() => {
                        if let Err(error) = job {
                            self.home.log(&format!("History worker stopped: {error}"));
                        }
                    }
                }
            }
            jobs.shutdown().await;
        }
    }

    async fn watch_agent(&self, registry: &Registry, agent: Arc<dyn Agent>) {
        let id = agent.id();
        let mut watcher = HistoryWatcher::new(registry, agent.as_ref());
        let mut state = WatchState::default();
        let mut installed = agent.snapshot().is_none_or(|info| info.installed);
        let mut requested = true;
        loop {
            watcher.refresh();
            let epoch = self.history_epoch.load(Ordering::Acquire);
            let explicit = epoch != state.epoch;
            if explicit {
                state.epoch = epoch;
                state.failed.clear();
                installed = agent.snapshot().is_none_or(|info| info.installed);
            }
            let mut interval = Duration::from_secs(3);
            if self.check_agent_enabled(id).is_ok() {
                let (visible, returned_at) = self.presence.snapshot();
                let input = WatchInput {
                    disk_store: watcher.disk_store,
                    installed,
                    fully_watched: watcher.watcher.is_some()
                        && watcher.watched.len() == watcher.paths.len(),
                    requested,
                    explicit,
                    runtime_running: visible && agent.runtime_running(),
                    visible,
                    returned_at,
                    has_open: visible && !watcher.disk_store && self.sessions.has_open(id),
                };
                let step = state.step(&input, Instant::now());
                let worked = step != Step::Idle;
                match step {
                    Step::Idle => {}
                    Step::Drain { protocol } => {
                        self.drain_watched(registry, &agent, &mut state, protocol)
                            .await;
                    }
                    Step::Scan { protocol } => {
                        requested = false;
                        self.scan_watched(registry, &agent, &mut state, protocol, explicit)
                            .await;
                    }
                }
                if worked && !state.queue.is_empty() {
                    interval = Duration::from_millis(250);
                }
            }
            tokio::select! {
                _ = time::sleep(interval) => {},
                _ = self.history_requested.notified() => {},
                Some(()) = watcher.changed.recv() => {
                    time::sleep(Duration::from_millis(350)).await;
                    while watcher.changed.try_recv().is_ok() {}
                    requested = true;
                    state.session_change = Some(Instant::now());
                },
            }
        }
    }

    async fn scan_watched(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        state: &mut WatchState,
        protocol: bool,
        explicit: bool,
    ) {
        let id = agent.id();
        let started = Instant::now();
        state.last_scan = Some(started);
        if protocol {
            state.last_protocol = Some(started);
        }
        let result = match self
            .scan(registry, agent, protocol, explicit, &state.failed)
            .await
        {
            Ok(mut synced) => {
                let result = self
                    .drain(registry, agent, &mut synced, Some(Duration::from_secs(3)))
                    .await;
                state.queue = std::mem::take(&mut synced.queue);
                state.queue_protocol = synced.protocol;
                state.queue_explicit = synced.explicit;
                state.scanned = synced.scanned;
                state.total = synced.total;
                state.offline = synced.offline.or(state.offline);
                state.failed.extend(synced.failures.drain(..));
                if (synced.indexed > 0 && state.queue.is_empty()) || synced.failed > 0 {
                    self.home.log(&format!(
                        "History {id}: {} sessions, {} transcripts indexed, {} failed ({:.2?})",
                        synced.total,
                        synced.indexed,
                        synced.failed,
                        started.elapsed()
                    ));
                }
                result.and(synced.protocol_error.map_or(Ok(()), Err))
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => state.succeeded(protocol),
            Err(error) => {
                let message = format!("History refresh for {id}: {error}");
                if state.failed_with(protocol, &message, Instant::now()) {
                    self.home.log(&message);
                }
            }
        }
    }

    async fn drain_watched(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        state: &mut WatchState,
        protocol: bool,
    ) {
        let mut synced = Synced {
            total: state.total,
            scanned: state.scanned,
            queue: std::mem::take(&mut state.queue),
            protocol,
            explicit: state.queue_explicit,
            ..Synced::default()
        };
        let started = Instant::now();
        let result = self
            .drain(registry, agent, &mut synced, Some(Duration::from_secs(3)))
            .await;
        state.queue = std::mem::take(&mut synced.queue);
        state.scanned = synced.scanned;
        state.failed.extend(synced.failures.drain(..));
        if state.queue.is_empty() && (synced.indexed > 0 || synced.failed > 0) {
            self.home.log(&format!(
                "History {}: {} sessions, {} transcripts indexed, {} failed ({:.2?})",
                agent.id(),
                synced.total,
                synced.indexed,
                synced.failed,
                started.elapsed()
            ));
        }
        if let Err(error) = result {
            let message = format!("History refresh for {}: {error}", agent.id());
            if state.failed_with(false, &message, Instant::now()) {
                self.home.log(&message);
            }
        }
    }
}
