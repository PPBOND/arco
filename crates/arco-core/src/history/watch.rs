use super::{
    Agent, Arc, Core, Duration, EventKind, HashSet, Instant, JoinSet, Ordering, RecursiveMode,
    Registry, Step, Synced, WatchInput, WatchState, Watcher, blocking, file_name, job, mpsc,
    relevant, time,
};

#[derive(Default)]
struct DirtyPaths {
    scan: bool,
    paths: HashSet<std::path::PathBuf>,
}

struct HistoryWatcher {
    #[cfg(feature = "codex")]
    wake: mpsc::Sender<()>,
    pending: Arc<std::sync::Mutex<DirtyPaths>>,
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
        let pending = Arc::new(std::sync::Mutex::new(DirtyPaths::default()));
        let dirty = pending.clone();
        let notify = wake.clone();
        let callback = move |event: notify::Result<notify::Event>| {
            let mut pending = dirty.lock().unwrap();
            match event {
                Ok(event) if !event.need_rescan() && !event.paths.is_empty() => {
                    if matches!(event.kind, EventKind::Access(_)) {
                        return;
                    }
                    for path in event.paths {
                        if !(disk_store && relevant(&agent_id, &path))
                            && !session_file.is_some_and(|check| {
                                file_name(&path)
                                    .is_some_and(|name| !name.ends_with("-shm") && check(name))
                            })
                        {
                            continue;
                        }
                        if matches!(
                            event.kind,
                            EventKind::Modify(
                                notify::event::ModifyKind::Data(_) | notify::event::ModifyKind::Any
                            )
                        ) && super::is_codex(&agent_id)
                            && path.extension().is_some_and(|ext| ext == "jsonl")
                            && pending.paths.len() < 256
                        {
                            pending.paths.insert(path);
                        } else {
                            pending.scan = true;
                        }
                    }
                }
                _ => pending.scan = true,
            }
            if pending.scan || !pending.paths.is_empty() {
                let _ = notify.try_send(());
            }
        };
        let watcher = if watch_paths.is_empty() {
            None
        } else {
            notify::recommended_watcher(callback).ok()
        };
        Self {
            #[cfg(feature = "codex")]
            wake,
            pending,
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
        self.shorten_summaries().await;
        #[cfg(feature = "acp")]
        self.forget_copies().await;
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

    /// Every scan and project list reads all summaries, so this comes before the first of them.
    async fn shorten_summaries(&self) {
        loop {
            let store = self.store.clone();
            match blocking(job("shorten", "all", None), move || {
                store.shorten_summaries()
            })
            .await
            {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    self.home.log(&format!("Shortening summaries: {error}"));
                    return;
                }
            }
        }
    }

    async fn watch_agent(&self, registry: &Arc<Registry>, agent: Arc<dyn Agent>) {
        let id = agent.id();
        let setup_registry = registry.clone();
        let setup_agent = agent.clone();
        let Ok(mut watcher) = tokio::task::spawn_blocking(move || {
            HistoryWatcher::new(&setup_registry, setup_agent.as_ref())
        })
        .await
        else {
            return;
        };
        let mut probe_at = Instant::now();
        let mut state = WatchState::default();
        let mut installed = agent.snapshot().is_none_or(|info| info.installed);
        let mut requested = true;
        loop {
            let refresh_requested = self.history_requested.notified();
            if watcher.watcher.is_some() && Instant::now() >= probe_at {
                let Ok(registered) = tokio::task::spawn_blocking(move || {
                    watcher.refresh();
                    watcher
                })
                .await
                else {
                    return;
                };
                watcher = registered;
                probe_at = Instant::now()
                    + if watcher.watched.len() == watcher.paths.len() {
                        super::FALLBACK_SCAN
                    } else {
                        Duration::from_secs(3)
                    };
            }
            let epoch = self.history_epoch.load(Ordering::Acquire);
            let explicit = epoch != state.epoch;
            if explicit {
                state.epoch = epoch;
                state.past = Default::default();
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
                // While hidden only the fallback inventory is due. A returning client or an
                // explicit refresh wakes this worker directly, including during a scan.
                if !visible && state.queue.is_empty() {
                    interval = if watcher.disk_store {
                        state.last_scan.map_or(super::FALLBACK_SCAN, |last| {
                            (last + super::FALLBACK_SCAN).saturating_duration_since(Instant::now())
                        })
                    } else {
                        super::FALLBACK_SCAN
                    };
                    if watcher.watcher.is_some() {
                        interval = interval.min(probe_at.saturating_duration_since(Instant::now()));
                    }
                }
                if worked && !state.queue.is_empty() {
                    interval = Duration::from_millis(250);
                } else if requested
                    && let Some(wait) = state
                        .change_ready_at()
                        .and_then(|ready| ready.checked_duration_since(Instant::now()))
                        .filter(|wait| !wait.is_zero())
                {
                    // Wake for a paced change when its wait ends, not at the next poll. A wait
                    // already over means another condition holds the scan, such as a hidden window.
                    interval = interval.min(wait);
                }
            }
            tokio::select! {
                _ = time::sleep(interval) => {},
                _ = refresh_requested => {},
                Some(()) = watcher.changed.recv() => {
                    time::sleep(Duration::from_millis(350)).await;
                    while watcher.changed.try_recv().is_ok() {}
                    let rescan = self.process_changes(id, &watcher).await;
                    if rescan {
                        // Recheck native registrations on the next reconciliation.
                        probe_at = probe_at.min(Instant::now() + Duration::from_secs(3));
                    }
                    requested |= rescan;
                    state.session_change = Some(Instant::now());
                },
            }
        }
    }

    async fn process_changes(&self, id: &str, watcher: &HistoryWatcher) -> bool {
        let dirty = std::mem::take(&mut *watcher.pending.lock().unwrap());
        #[cfg(feature = "codex")]
        if !dirty.scan && self.check_agent_enabled(id).is_ok() && self.presence.snapshot().0 {
            let mut rescan = false;
            for path in dirty.paths {
                match self.index_changed_rollout(id, path.clone()).await {
                    Ok(Some(false)) => {}
                    Ok(Some(true)) => {
                        watcher.pending.lock().unwrap().paths.insert(path);
                        let _ = watcher.wake.try_send(());
                    }
                    _ => rescan = true,
                }
            }
            return rescan;
        }
        let _ = (dirty, id);
        true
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
            .scan(registry, agent, protocol, explicit, &state.past)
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
                state.past.record(&mut synced);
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
        state.last_cost = started.elapsed();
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
        state.past.record(&mut synced);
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
