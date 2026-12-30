use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use arco_agent_api::{AgentError, Result, SessionRecord};
use arco_proto::{rpc::*, *};
use serde_json::Value;
use tokio::sync::{Mutex, Notify, broadcast, watch};

#[cfg(feature = "codex")]
#[path = "codex_cli.rs"]
pub mod codex_cli;

use crate::{
    bad_request, files, git,
    home::{AgentState, Home},
    internal, not_found, now, page_limit, rate_limits,
    registry::Registry,
    sessions::Sessions,
    storage::{Filter, Index, SearchScope},
    updater::{GithubReleasesUpdater, UpdateDriver},
    voice::VoiceManager,
    workspace::review,
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowTheme {
    pub theme: Option<String>,
    pub background: Option<String>,
}

mod workspace_access;
#[cfg(test)]
use workspace_access::review_key;

type MentionCache = BTreeMap<
    (String, String, String, Option<String>),
    (std::time::Instant, Vec<arco_proto::MentionTarget>),
>;

pub struct Core {
    #[cfg(feature = "codex")]
    cli_switch: Mutex<()>,
    registry: RwLock<Arc<Registry>>,
    pub(crate) registry_changed: watch::Sender<()>,
    theme: watch::Sender<WindowTheme>,
    badge: watch::Sender<u32>,
    language: watch::Sender<Option<String>>,
    notify_tx: broadcast::Sender<NotifyParams>,
    pub(crate) store: Arc<Index>,
    pub(crate) sessions: Sessions,
    pub(crate) child_tools: crate::sessions::ChildTools,
    pub(crate) computer_tools: crate::sessions::ChildTools,
    pub(crate) revoke_computer: watch::Sender<()>,
    pub(crate) workflows: crate::workflows::Workflows,
    pub(crate) ledger_store: crate::conversation::Ledger,
    mention_cache: std::sync::Mutex<MentionCache>,
    pub(crate) history_edits: tokio::sync::RwLock<()>,
    /// Odd while an edit holds `history_edits` for writing, and changed again when it ends.
    history_edit_generation: AtomicU64,
    #[cfg(feature = "codex")]
    pub(crate) history_reads: Arc<tokio::sync::Semaphore>,
    #[cfg(feature = "codex")]
    pub(crate) usage_scans: Arc<tokio::sync::Semaphore>,
    #[cfg(feature = "codex")]
    pub(crate) projections: Arc<crate::history::ProjectionCache>,
    pub(crate) native_reads: Arc<crate::history::ReadCache>,
    pub(crate) usage: Arc<crate::usage::Usage>,
    pub(crate) file_finder: Arc<Mutex<files::Finder>>,
    git_context: review::ContextCache,
    git: Arc<git::Caches>,
    #[cfg(feature = "codex")]
    pub(crate) codex_rollouts: RwLock<HashMap<String, crate::history::CodexRollouts>>,
    pub(crate) events: broadcast::Sender<Arc<ServerEvent>>,
    detection: RwLock<Detection>,
    detection_refresh: Mutex<()>,
    sign_ins: accounts::SignIns,
    #[cfg(all(feature = "claude", feature = "codex"))]
    mcp_sign_ins: mcp::McpSignIns,
    harnesses: harnesses::Harnesses,
    catalogue_loads: std::sync::Mutex<BTreeMap<String, std::sync::Weak<CatalogueLoad>>>,
    pub(crate) history_requested: Notify,
    pub(crate) index_requested: Notify,
    /// Bumped when the user asks for fresh history; watchers then also ask the agents themselves.
    pub(crate) history_epoch: AtomicU64,
    pub(crate) presence: crate::presence::Presence,
    pub(crate) project_refresh_requested: AtomicBool,
    shutting_down: AtomicBool,
    /// Everything was stopped for an update, and the user has written nothing since.
    updating: AtomicBool,
    voice: VoiceManager,
    updater: RwLock<Arc<dyn UpdateDriver>>,
    login_item: RwLock<Option<Arc<LoginItem>>>,
    pub home: Home,
}

/// Reads or changes whether the desktop starts when the user signs in to the computer.
pub type LoginItem = dyn Fn(Option<bool>) -> std::result::Result<bool, String> + Send + Sync;

/// Serializes reads of one catalogue. `loaded` counts the reads that succeeded, so a waiter can
/// tell a finished read from one that failed and left an older cache behind.
#[derive(Default)]
struct CatalogueLoad {
    lock: Mutex<()>,
    loaded: AtomicU64,
}

#[derive(Default)]
struct Detection {
    // Only completed probes are eligible for catalogue lookups during a cold scan.
    ready: BTreeMap<String, AgentInfo>,
    // Only completed explicit refreshes satisfy other queued refresh requests.
    last_refresh: Option<Arc<()>>,
    agents: Option<Vec<AgentInfo>>,
    pending_rate_limits: BTreeSet<String>,
    external_rate_limits: rate_limits::Feed,
}

impl Detection {
    fn known(&self, id: &str) -> Option<&AgentInfo> {
        match &self.agents {
            Some(agents) => agents.iter().find(|info| info.id == id),
            None => self.ready.get(id),
        }
    }
}

/// Snapshots of the agents `previous` does not describe. A snapshot checks the agent's binary on
/// disk, which for an agent that is not installed means probing every PATH directory, so each
/// runs on the blocking pool beside the others.
async fn snapshots(
    registry: &Registry,
    previous: &[AgentInfo],
) -> HashMap<String, Option<AgentInfo>> {
    let described: HashSet<&str> = previous.iter().map(|info| info.id.as_str()).collect();
    let reads: Vec<_> = registry
        .all()
        .filter(|agent| !described.contains(agent.id()))
        .map(|agent| {
            let agent = agent.clone();
            tokio::task::spawn_blocking(move || (agent.id().to_owned(), agent.snapshot()))
        })
        .collect();
    let mut snapshots = HashMap::with_capacity(reads.len());
    for read in reads {
        let (id, snapshot) = read
            .await
            .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()));
        snapshots.insert(id, snapshot);
    }
    snapshots
}

/// A history edit in progress. Dropping it advances the generation before releasing the lock.
pub(crate) struct HistoryEdit<'a> {
    _guard: tokio::sync::RwLockWriteGuard<'a, ()>,
    generation: &'a AtomicU64,
}

impl Drop for HistoryEdit<'_> {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

mod accounts;
mod agents;
mod callback;
pub use callback::callback_port;
mod catalogue;
mod harnesses;
mod maintenance;
#[cfg(all(feature = "claude", feature = "codex"))]
mod mcp;
#[cfg(feature = "pi")]
pub(crate) mod model_services;
mod preferences;
mod projects;
mod threads;

impl Core {
    pub fn new(home: Home, registry: Registry) -> Arc<Self> {
        let registry = registry.in_folder(home.root());
        let store = Index::open(home.root()).unwrap_or_else(|error| {
            home.log(&format!("Index unavailable: {error}"));
            Index::temporary()
        });
        let local_prefs = home.prefs("local");
        let theme = watch::channel(window_theme(&local_prefs)).0;
        let language = watch::channel(window_language(&local_prefs)).0;
        let badge = watch::channel(0).0;
        Self::restore_thread_origins(&store, &home);
        store.list_added_agents(registry.all().map(|agent| agent.id()));
        #[cfg(any(feature = "claude", feature = "codex"))]
        for line in crate::mcp::left_out(&home.settings_snapshot(), home.root()) {
            home.log(&line);
        }
        let external_rate_limits = rate_limits::load(home.root()).unwrap_or_default();
        let events = broadcast::channel(1024).0;
        let told = events.clone();
        home.on_settings_changed(move || {
            let _ = told.send(Arc::new(ServerEvent::SettingsChanged {}));
        });
        let core = Arc::new(Self {
            #[cfg(feature = "codex")]
            cli_switch: Mutex::new(()),
            ledger_store: crate::conversation::Ledger::deferred(&home),
            mention_cache: Default::default(),
            home,
            registry: RwLock::new(Arc::new(registry)),
            registry_changed: watch::channel(()).0,
            theme,
            badge,
            language,
            notify_tx: broadcast::channel(64).0,
            store: Arc::new(store),
            sessions: Sessions::default(),
            child_tools: Default::default(),
            computer_tools: Default::default(),
            revoke_computer: watch::channel(()).0,
            workflows: Default::default(),
            history_edits: tokio::sync::RwLock::default(),
            history_edit_generation: AtomicU64::new(0),
            #[cfg(feature = "codex")]
            history_reads: Arc::new(tokio::sync::Semaphore::new(2)),
            #[cfg(feature = "codex")]
            usage_scans: Arc::new(tokio::sync::Semaphore::new(1)),
            #[cfg(feature = "codex")]
            projections: Arc::default(),
            native_reads: Arc::default(),
            usage: Arc::default(),
            file_finder: Arc::default(),
            git_context: review::ContextCache::default(),
            git: Arc::default(),
            #[cfg(feature = "codex")]
            codex_rollouts: RwLock::default(),
            events,
            detection: RwLock::new(Detection {
                external_rate_limits,
                ..Detection::default()
            }),
            detection_refresh: Mutex::new(()),
            sign_ins: Default::default(),
            #[cfg(all(feature = "claude", feature = "codex"))]
            mcp_sign_ins: Default::default(),
            harnesses: Default::default(),
            catalogue_loads: Default::default(),
            history_requested: Notify::new(),
            index_requested: Notify::new(),
            history_epoch: AtomicU64::new(0),
            presence: crate::presence::Presence::default(),
            project_refresh_requested: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            updating: AtomicBool::new(false),
            voice: VoiceManager::default(),
            login_item: Default::default(),
            updater: RwLock::new(Arc::new(GithubReleasesUpdater)),
        });
        core.recover_children();
        core.start_ledger();
        core
    }

    fn restore_thread_origins(store: &crate::storage::Index, home: &Home) {
        match store.created_in_arco() {
            Ok(mut ids) => {
                home.read_state(|state| {
                    ids.retain(|id| {
                        !state
                            .threads
                            .get(id)
                            .is_some_and(|overlay| overlay.created_here)
                    });
                });
                if !ids.is_empty()
                    && let Err(error) = home.change_state(|state| {
                        for id in ids {
                            state.threads.entry(id).or_default().created_here = true;
                        }
                    })
                {
                    home.log(&format!("Could not keep Arco session origins: {error}"));
                }
            }
            Err(error) => home.log(&format!("Could not read Arco session origins: {error}")),
        }
        if let Ok(voice_root) = home.voice_root()
            && voice_root.is_dir()
        {
            crate::voice::cleanup_stale_temp(&voice_root, Some(Duration::from_secs(1800)));
        }
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    /// Whether what Arco has to say to an agent is only kept, because Arco is about to end.
    pub(crate) fn keeps_messages(&self) -> bool {
        self.is_shutting_down() || self.updating.load(Ordering::Acquire)
    }

    /// The user goes on, so there is no update after all.
    pub(crate) fn goes_on(&self) {
        self.updating.store(false, Ordering::Release);
    }

    pub fn theme_watch(&self) -> watch::Receiver<WindowTheme> {
        self.theme.subscribe()
    }

    pub fn badge_watch(&self) -> watch::Receiver<u32> {
        self.badge.subscribe()
    }

    pub fn language_watch(&self) -> watch::Receiver<Option<String>> {
        self.language.subscribe()
    }

    pub fn notify_subscribe(&self) -> broadcast::Receiver<NotifyParams> {
        self.notify_tx.subscribe()
    }

    pub fn emit_navigate(&self, thread_id: String) {
        self.publish(ServerEvent::AppNavigate { thread_id });
    }

    pub(crate) fn set_badge(&self, count: u32) {
        self.badge.send_if_modified(|current| {
            if *current == count {
                return false;
            }
            *current = count;
            true
        });
    }

    pub(crate) fn notify(&self, params: NotifyParams) {
        let settings = self.home.settings_snapshot();
        if settings.notifications_enabled
            && matches!(
                settings.notifications.mode,
                NotificationMode::Notifications | NotificationMode::NotificationsAndSound
            )
        {
            let _ = self.notify_tx.send(params);
        }
    }

    pub(crate) async fn rollback_thread(
        self: &Arc<Self>,
        params: ThreadRollbackParams,
    ) -> Result<(ThreadOpenResult, Arc<crate::sessions::Thread>)> {
        if params.before_turn_id.trim().is_empty() {
            return Err(bad_request("Rollback requires a turn ID"));
        }
        let core = self.clone();
        tokio::spawn(async move {
            let thread = core.thread(&params.thread_id).await?;
            let snapshot = thread
                .rollback(
                    &params.before_turn_id,
                    &params.last_seen_user_message_id,
                    params.force == Some(true),
                )
                .await?;
            Ok((snapshot, thread))
        })
        .await
        .map_err(internal)?
    }

    pub(crate) async fn side_question(
        self: &Arc<Self>,
        params: ThreadSideQuestionParams,
    ) -> Result<ThreadSideQuestionResult> {
        if params.question.trim().is_empty() {
            return Err(bad_request("Side question is empty"));
        }
        let answer = self
            .thread(&params.thread_id)
            .await?
            .side_question(&params.question)
            .await?;
        Ok(ThreadSideQuestionResult { answer })
    }

    pub(crate) async fn rewind_thread_files(
        self: &Arc<Self>,
        params: ThreadRewindFilesParams,
    ) -> Result<RewindFilesResult> {
        let core = self.clone();
        tokio::spawn(async move {
            core.thread(&params.thread_id)
                .await?
                .rewind_files(
                    &params.user_message_id,
                    params.dry_run,
                    params.displays_skipped_links.unwrap_or(false),
                )
                .await
        })
        .await
        .map_err(internal)?
    }

    pub(crate) fn prefs_set(&self, device_id: &str, prefs: Value) -> Result<()> {
        self.home.change_state(|state| {
            state.prefs.insert(device_id.into(), prefs);
        })?;
        if device_id == "local" {
            self.home.read_state(|state| {
                let local = &state.prefs["local"];
                let theme = window_theme(local);
                self.theme.send_if_modified(|current| {
                    if *current == theme {
                        return false;
                    }
                    *current = theme;
                    true
                });
                let language = window_language(local);
                self.language.send_if_modified(|current| {
                    if *current == language {
                        return false;
                    }
                    *current = language;
                    true
                });
            });
        }
        Ok(())
    }

    pub(crate) fn request_history_refresh(&self) {
        self.history_epoch.fetch_add(1, Ordering::AcqRel);
        self.history_requested.notify_waiters();
    }

    pub(crate) fn request_project_refresh(&self) {
        self.project_refresh_requested
            .store(true, Ordering::Release);
        self.index_requested.notify_one();
    }

    pub fn registry(&self) -> Arc<Registry> {
        self.registry.read().unwrap().clone()
    }

    /// Edits a conversation's native history (rollback or purge). Background indexing reads
    /// transcripts without the lock, so the generation tells it whether an edit began or ended
    /// during a read.
    pub(crate) async fn begin_history_edit(&self) -> HistoryEdit<'_> {
        let guard = self.history_edits.write().await;
        self.history_edit_generation.fetch_add(1, Ordering::AcqRel);
        HistoryEdit {
            _guard: guard,
            generation: &self.history_edit_generation,
        }
    }

    /// The generation a lock-free transcript read starts under. An edit in progress is waited
    /// out first, since its native files may be half rewritten.
    pub(crate) async fn history_read_generation(&self) -> u64 {
        loop {
            let generation = self.history_edit_generation.load(Ordering::Acquire);
            if generation.is_multiple_of(2) {
                return generation;
            }
            drop(self.history_edits.read().await);
        }
    }

    /// Holds `history_edits` for reading while a batch read at `generation` is written. Returns
    /// `None` when an edit began or ended since, so the batch would store stale history.
    pub(crate) async fn history_write_guard(
        &self,
        generation: u64,
    ) -> Option<tokio::sync::RwLockReadGuard<'_, ()>> {
        let guard = self.history_edits.read().await;
        (self.history_edit_generation.load(Ordering::Acquire) == generation).then_some(guard)
    }

    /// Lists follow the agents the user added, since a missing one's sessions cannot be opened.
    /// Clients reload their lists when that set changes.
    pub(crate) fn install_registry(&self, next: Registry) {
        let changed = self
            .store
            .list_added_agents(next.all().map(|agent| agent.id()));
        *self.registry.write().unwrap() = Arc::new(next);
        if changed {
            self.publish(ServerEvent::AppResync {});
        }
    }

    /// Threads some device still shows as finished but not yet seen.
    pub(crate) fn unread_completed(&self) -> std::collections::HashSet<String> {
        self.home.read_state(|state| {
            state
                .prefs
                .values()
                .filter_map(|prefs| prefs.get("unreadCompleted")?.as_object())
                .flat_map(|unread| {
                    unread
                        .iter()
                        .filter(|(_, marked)| **marked == true)
                        .map(|(id, _)| id.clone())
                })
                .collect()
        })
    }

    pub(crate) async fn session_worker(self: Arc<Self>) {
        self.clear_unfinished_worktrees().await;
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let minutes = self.home.settings_snapshot().idle_release_minutes;
            let idle = (minutes != 0).then(|| Duration::from_secs(u64::from(minutes) * 60));
            #[cfg(feature = "codex")]
            self.projections.expire();
            self.native_reads.expire();
            if let Ok(mut finder) = self.file_finder.try_lock() {
                finder.expire();
            }
            self.sessions.maintenance(idle, &self).await;
            #[cfg(all(windows, target_arch = "x86_64"))]
            self.check_magpie_when_idle();
            self.registry()
                .release_idle(|id| self.sessions.has_live(id), idle)
                .await;
            self.voice.evict_idle(Duration::from_secs(300)).await;
            self.log_native_drift();
        }
    }

    pub async fn prepare_for_update(&self) {
        // That a child is stopped now is no reason to set its parent to work.
        self.updating.store(true, Ordering::Release);
        let mut tasks = tokio::task::JoinSet::new();
        for thread in self.sessions.snapshot() {
            thread.expect_no_turns();
            tasks.spawn(async move { thread.shutdown().await });
        }
        while tasks.join_next().await.is_some() {}
        for actor in self.sessions.snapshot() {
            match tokio::task::spawn_blocking(move || {
                actor.flush_family();
                actor.flush_index(true)
            })
            .await
            {
                Ok(Ok(changes)) => self.publish_history(changes),
                Ok(Err(error)) => self.home.log(&format!("Final live index write: {error}")),
                Err(error) => self
                    .home
                    .log(&format!("Joining final live index writer: {error}")),
            }
        }
        self.voice.unload().await;
        self.registry().shutdown().await;
        self.log_native_drift();
    }

    pub fn exit_work(&self) -> Vec<crate::ExitWork> {
        self.sessions.exit_work()
    }

    pub fn has_active_work(&self) -> bool {
        self.sessions.has_active_work()
    }

    pub(crate) fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.revoke_computer.send_replace(());
    }

    pub async fn shutdown(&self) {
        self.begin_shutdown();
        for actor in self.sessions.snapshot() {
            actor.wake_route_waiter();
        }
        self.prepare_for_update().await;
        self.finish_ledger().await;
    }

    pub(crate) fn log_native_drift(&self) {
        for message in arco_agent_api::drift::drain() {
            self.home.log(&message);
        }
    }

    pub(crate) fn broadcast(&self, event: Arc<ServerEvent>) {
        let _ = self.events.send(event);
    }

    pub(crate) fn publish(&self, mut event: ServerEvent) {
        match &mut event {
            ServerEvent::ThreadsUpserted { threads } => {
                self.home.read_state(|state| {
                    threads.retain(|thread| {
                        !state
                            .threads
                            .get(&thread.id)
                            .is_some_and(|overlay| overlay.deleted)
                    });
                });
                if threads.is_empty() {
                    return;
                }
            }
            ServerEvent::ThreadCompleted { thread } if self.thread_deleted(&thread.id) => return,
            _ => {}
        }
        self.broadcast(Arc::new(event));
    }
}

mod option_cache;
use option_cache::{cache_options, option_key, options_version};

pub(crate) fn summary(agent_id: &str, record: SessionRecord) -> ThreadSummary {
    let record = record.classify(agent_id).shorten();
    ThreadSummary {
        id: format!("{agent_id}:{}", record.native_id),
        agent_id: agent_id.into(),
        native_id: record.native_id,
        title: record.title,
        preview: record.preview,
        cwd: record
            .cwd
            .map(|path| files::normalize(&path).to_string_lossy().into_owned()),
        created_at: record.created_at,
        updated_at: record.updated_at,
        source: record.source,
        origin: record.origin,
        status: ThreadStatus::Idle,
        unseen_failure_id: None,
        can_accept_direct_input: None,
        parent_led: false,
        after_answer: None,
        last_turn: None,
        live: false,
        resumable: record.resumable,
        parent: None,
        child_count: 0,
        model: record.model,
        archived: false,
        pinned: false,
        internal: record.internal,
    }
}

fn project_at(path: String) -> Project {
    let local = || {
        let folder = Path::new(&path);
        let label = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        (label, folder.is_dir())
    };
    #[cfg(windows)]
    let (name, exists) = crate::ssh_projects::project(&path).unwrap_or_else(local);
    #[cfg(not(windows))]
    let (name, exists) = local();
    Project {
        name,
        exists,
        path,
        pinned: false,
        hidden: false,
        added: false,
        thread_count: 0,
        last_activity_at: None,
        root_thread_count: 0,
        last_root_activity_at: None,
    }
}

fn window_language(prefs: &Value) -> Option<String> {
    let lang = prefs.get("language").and_then(Value::as_str)?;
    matches!(
        lang,
        "en" | "zh" | "zh-Hant" | "ja" | "ko" | "es" | "de" | "fr" | "system"
    )
    .then(|| lang.to_owned())
}

fn window_theme(prefs: &Value) -> WindowTheme {
    WindowTheme {
        theme: prefs
            .get("theme")
            .and_then(Value::as_str)
            .map(str::to_owned),
        background: prefs
            .get("themeBg")
            .and_then(Value::as_str)
            .filter(|color| {
                color.strip_prefix('#').is_some_and(|hex| {
                    hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
            .map(str::to_owned),
    }
}

fn normalize_agent_options(agent_id: &str, options: &mut [arco_proto::ConfigOption]) {
    if agent_id == "goose" {
        arco_agent_api::normalize_goose_modes(options);
    }
    #[cfg(feature = "acp")]
    if arco_proto::harness_of(agent_id) == "antigravity" {
        arco_agent_acp::ensure_antigravity_turbo_option(options);
    }
    #[cfg(not(feature = "acp"))]
    let _ = agent_id;
    arco_agent_api::normalize_option_danger(options);
}

#[cfg(test)]
mod tests;
