use crate::{Conversation, assets};
use arco_proto::{
    AgentInfo, ConfigOption, ContentBlock, MentionTarget, Project, QueuedMessage, SlashCommand,
    ThreadSummary, ThreadUsage,
};
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The occurrences of a find in one matching message; at least the message itself.
fn find_count(found: &Value) -> usize {
    found["count"]
        .as_u64()
        .map_or(1, |count| count.max(1) as usize)
}

pub enum Pending {
    Models(u64),
    ConversationUsage(String, u64),
    ActiveMember(String, u64),
    RestoreLast(String),
    Bindings(Vec<String>),
    Past(String, u64),
    ConversationHealth(String, u64),
    ReservationStatus(String, u64),
    ConversationPage(String, u64),
    LoadTargets(u64),
    SlashCatalog(u64),
    SwitchTargets(u64),
    PrepareSwitch(u64),
    RoutePreview(String, Value),
    RecoveredBody(String),
    WorkspaceFiles {
        cwd: String,
        read: crate::workspace::files::Read,
    },
    Completion {
        epoch: u64,
        request: u64,
        files: bool,
    },
    SideQuestion {
        thread: String,
        index: usize,
        id: u64,
    },
    History {
        epoch: u64,
        dry_run: bool,
    },
    Child {
        epoch: u64,
        read: crate::child::Read,
    },
    #[cfg(windows)]
    Voice {
        epoch: u64,
        operation: u64,
        cleanup: bool,
    },
    #[cfg(windows)]
    VoiceModel {
        id: String,
        install: bool,
    },
    Preferences(crate::preferences::Write),
    Unread {
        requested: HashSet<String>,
        remaining: Vec<String>,
        started: u64,
        epoch: u64,
    },
    Active {
        started: u64,
        request: u64,
    },
    Worktrees(String),
    GitBranches(String),
    CreateWorktree {
        cwd: String,
        generation: u64,
    },
    Page {
        scope: crate::catalogue::Scope,
        revision: u64,
        started: u64,
    },
    Option(OptionChange),
    EnableCodex {
        profile: String,
        generation: u64,
    },
    SelectCodex {
        profile: String,
        generation: u64,
    },
    Data(&'static str, u64, u64),
    InlineImage(crate::inline_images::Key),
    Blame {
        generation: u64,
        epoch: u64,
    },
    ReviewNote {
        stage: (String, String, Option<String>),
        generation: u64,
        text: String,
        selection: (String, u32, u32),
    },
    Sent {
        thread: String,
        text: String,
        attachments: Vec<ContentBlock>,
        reviews: Vec<crate::review::Draft>,
        replies: Vec<crate::replies::Reply>,
        method: &'static str,
        params: Value,
        generation: u64,
    },
    EditQueue {
        thread: String,
        queue_id: String,
        content: Vec<ContentBlock>,
    },
    Attachment {
        thread: String,
        path: String,
        inline_images: bool,
    },
    Tool {
        generation: u64,
        id: String,
        ordinal: u64,
        revision: u64,
    },
    Action {
        method: &'static str,
        params: Value,
        generation: u64,
    },
    Context {
        generation: u64,
        snapshot: String,
        old_line: u32,
        new_line: u32,
        count: u32,
    },
}
pub struct OptionChange {
    thread: String,
    agent: String,
    cwd: String,
    option: ConfigOption,
    value: String,
    /// The value shown before this change, restored when the agent refuses it.
    previous: String,
    model: String,
    generation: u64,
    revision: u64,
}
#[derive(Clone)]
pub enum ToolLoad {
    Loading,
    Failed(String),
}

#[derive(Default)]
pub struct AnswerDraft {
    pub selected: BTreeMap<String, Vec<String>>,
    pub free: HashMap<String, String>,
}

#[cfg(test)]
#[path = "option_refresh_tests.rs"]
mod option_refresh_tests;

pub struct Product {
    pub notices: crate::notices::Notices,
    pub history_edit: crate::history_actions::Edit,
    pub focus_composer: bool,
    pub reply_open: bool,
    pub reply_shown: bool,
    pub ready: bool,
    pub prefs: Value,
    pub settings: Value,
    pub agents: Vec<AgentInfo>,
    pub(crate) codex_profiles: crate::settings::agents::CodexProfiles,
    pub projects: Vec<Project>,
    pub(crate) project_index: std::sync::OnceLock<HashMap<String, usize>>,
    pub options: Vec<ConfigOption>,
    pub(crate) model_catalog: crate::chat::ModelCatalog,
    pub commands: Vec<SlashCommand>,
    pub queue: Vec<QueuedMessage>,
    pub usage: ThreadUsage,
    pub thread: Option<ThreadSummary>,
    pub agent: String,
    pub cwd: String,
    pub new_options: crate::options::Draft,
    pub new_thread_open: bool,
    pub option_edits: HashMap<(String, String), u64>,
    pub attachments: crate::drafts::Attachments,
    pub reviews: HashMap<String, Vec<crate::review::Draft>>,
    pub review_receipts: HashMap<
        String,
        (
            String,
            Vec<crate::review::Draft>,
            Vec<crate::replies::Reply>,
        ),
    >,
    pub replies: HashMap<String, Vec<crate::replies::Reply>>,
    pub selection_actions: crate::replies::Selection,
    pub draft_store: crate::drafts::State,
    pub(crate) usage_view: crate::completions::UsageView,
    pub(crate) logical: crate::continuity::Routes,
    pub(crate) past: crate::continuity::Past,
    pub(crate) inactive_route: Option<(String, String)>,
    pub(crate) policy_fields: [String; 2],
    pub(crate) conversation_usage: Option<(String, Value)>,
    pub(crate) recovered_blocks: HashMap<String, Vec<ContentBlock>>,
    pub(crate) recovered_context: HashMap<String, String>,
    pub(crate) switch_menu: crate::chat::SwitchMenu,
    pub(crate) routes: HashMap<String, crate::completions::Selection>,
    pub completions: crate::completions::State,
    pub side_questions: crate::side_questions::State,
    pub mentioned: HashMap<String, std::collections::BTreeSet<String>>,
    pub mentions: Vec<MentionTarget>,
    pub search: crate::search::Search,
    pub find: String,
    pub find_results: Value,
    pub find_open: bool,
    /// The occurrence shown, counted across the occurrences of every matching message.
    pub find_at: usize,
    pub find_total: usize,
    pub settings_page: Option<String>,
    pub remote: Value,
    pub pairing: Value,
    /// Whether Arco starts at sign-in, read from the system when General is next drawn after
    /// the window shows or Settings opens.
    pub autostart: Option<bool>,
    pub update: Value,
    pub update_due: Option<std::time::Instant>,
    pub update_checked: bool,
    pub update_auto_request: Option<u64>,
    pub voice: Value,
    pub raw: crate::tool_log::Raw,
    pub raw_open: bool,
    pub pending: HashMap<u64, Pending>,
    pub next: u64,
    pub recovery: HashMap<String, (&'static str, Value)>,
    pub question_drafts: HashMap<(String, String), AnswerDraft>,
    pub expanded: HashSet<String>,
    pub children_open: HashSet<String>,
    pub catalog_ids: HashMap<String, usize>,
    pub sidebar_dirty: bool,
    pub sidebar_selected: String,
    pub sidebar_expires: Option<i64>,
    pub sidebar: Vec<crate::sidebar::Row>,
    pub catalog_cursor: Option<String>,
    pub catalog_loaded: bool,
    pub catalog_again: bool,
    pub catalog_clock: u64,
    pub catalog_started: u64,
    pub catalog_changes: HashMap<String, u64>,
    pub pages: HashMap<crate::catalogue::Scope, crate::catalogue::Page>,
    pub worktrees: crate::worktree_cache::Worktrees,
    pub worktrees_pending: HashMap<String, u64>,
    pub worktrees_queue: std::collections::VecDeque<String>,
    pub project_picker: crate::chat::project_picker::State,
    pub new_worktree: crate::chat::new_worktree::State,
    pub pending_sends: HashSet<String>,
    pub confirm: Option<(&'static str, Value, String)>,
    pub confirm_shown: Option<(&'static str, Value, String)>,
    #[cfg(windows)]
    pub pending_update: Option<crate::native_updater::Installer>,
    pub composer_focused: bool,
    pub fields: HashMap<String, String>,
    pub fonts_key: Option<(String, String, String)>,
    #[cfg(windows)]
    pub font_picker: crate::font_picker::FontPicker,
    pub revisions: HashMap<&'static str, u64>,
    pub connected: bool,
    pub host_badge: u32,
    pub applied_badge: Option<u32>,
    pub host_language: Option<&'static str>,
    pub notifications: Vec<arco_proto::rpc::NotifyParams>,
    pub visible: bool,
    pub app_info: Option<arco_proto::rpc::AppInfo>,
    pub theme_edit: Option<Value>,
    pub theme_variant: String,
    pub theme_preview: Option<Value>,
    pub resize_prefs: serde_json::Map<String, Value>,
    pub(crate) pref_store: crate::preferences::Store,
    pub tool_loads: HashMap<String, ToolLoad>,
    pub tool_disclosures: HashMap<String, crate::work_log::Disclosure>,
    pub auth: Option<arco_proto::rpc::AuthenticateResult>,
    pub auth_agent: Option<String>,
    pub auth_request: Option<u64>,
    pub auth_shown: bool,
    pub auth_focused: bool,
}

impl Default for Product {
    fn default() -> Self {
        Self {
            notices: Default::default(),
            history_edit: Default::default(),
            focus_composer: false,
            reply_open: false,
            reply_shown: false,
            ready: false,
            prefs: json!({}),
            settings: json!({}),
            agents: Vec::new(),
            codex_profiles: Default::default(),
            projects: Vec::new(),
            project_index: Default::default(),
            options: Vec::new(),
            model_catalog: Default::default(),
            commands: Vec::new(),
            queue: Vec::new(),
            usage: ThreadUsage::default(),
            thread: None,
            agent: String::new(),
            cwd: String::new(),
            new_options: Default::default(),
            new_thread_open: false,
            option_edits: HashMap::new(),
            attachments: Default::default(),
            reviews: HashMap::new(),
            review_receipts: HashMap::new(),
            replies: HashMap::new(),
            selection_actions: Default::default(),
            draft_store: Default::default(),
            usage_view: Default::default(),
            logical: Default::default(),
            past: Default::default(),
            inactive_route: None,
            policy_fields: Default::default(),
            conversation_usage: None,
            recovered_blocks: Default::default(),
            recovered_context: Default::default(),
            switch_menu: Default::default(),
            routes: Default::default(),
            completions: Default::default(),
            side_questions: Default::default(),
            mentioned: HashMap::new(),
            mentions: Vec::new(),
            search: Default::default(),
            find: String::new(),
            find_results: Value::Null,
            find_open: false,
            find_at: 0,
            find_total: 0,
            settings_page: None,
            remote: Value::Null,
            pairing: Value::Null,
            autostart: None,
            update: Value::Null,
            update_due: None,
            update_checked: false,
            update_auto_request: None,
            voice: Value::Null,
            raw: Default::default(),
            raw_open: false,
            pending: HashMap::new(),
            next: 0,
            recovery: HashMap::new(),
            question_drafts: HashMap::new(),
            expanded: HashSet::new(),
            children_open: HashSet::new(),
            catalog_ids: HashMap::new(),
            sidebar_dirty: true,
            sidebar_selected: String::new(),
            sidebar_expires: None,
            sidebar: Vec::new(),
            catalog_cursor: None,
            catalog_loaded: false,
            catalog_again: false,
            catalog_clock: 0,
            catalog_started: 0,
            catalog_changes: HashMap::new(),
            pages: HashMap::new(),
            worktrees: Default::default(),
            worktrees_pending: HashMap::new(),
            worktrees_queue: std::collections::VecDeque::new(),
            project_picker: Default::default(),
            new_worktree: Default::default(),
            pending_sends: HashSet::new(),
            confirm: None,
            confirm_shown: None,
            #[cfg(windows)]
            pending_update: None,
            composer_focused: false,
            fields: HashMap::new(),
            fonts_key: None,
            #[cfg(windows)]
            font_picker: Default::default(),
            revisions: HashMap::new(),
            connected: false,
            host_badge: 0,
            applied_badge: None,
            host_language: None,
            notifications: Vec::new(),
            visible: false,
            app_info: None,
            theme_edit: None,
            theme_variant: "light".into(),
            theme_preview: None,
            resize_prefs: serde_json::Map::new(),
            pref_store: Default::default(),
            tool_loads: HashMap::new(),
            tool_disclosures: HashMap::new(),
            auth: None,
            auth_agent: None,
            auth_request: None,
            auth_shown: false,
            auth_focused: false,
        }
    }
}
impl Product {
    pub(crate) fn disabled_agents(&self) -> HashSet<&str> {
        self.settings["agents"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, settings)| settings["enabled"] == false)
            .map(|(id, _)| id.as_str())
            .chain(
                self.settings["customAcpAgents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|agent| agent["enabled"] == false)
                    .filter_map(|agent| agent["id"].as_str()),
            )
            .collect()
    }
    pub(crate) fn usable_agents(&self) -> impl Iterator<Item = &AgentInfo> {
        let disabled = self.disabled_agents();
        self.agents.iter().filter(move |agent| {
            agent.installed && agent.error.is_none() && !disabled.contains(agent.id.as_str())
        })
    }
}

impl Conversation {
    #[cfg(windows)]
    pub(crate) fn startup_updates(&mut self, waker: cpui::Waker) {
        if !self.product.ready
            || !self.product.connected
            || self.product.update_checked
            || self.product.app_info.is_none()
            || self.core.upgrade().is_none()
        {
            return;
        }
        let now = std::time::Instant::now();
        let due = *self.product.update_due.get_or_insert_with(|| {
            let delay = std::time::Duration::from_millis(4500);
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                waker.wake();
            });
            now + delay
        });
        if now >= due {
            self.fetch("app.checkUpdate", json!({}), "update");
            self.product.update_auto_request = Some(self.product.next);
        }
    }
    pub(crate) fn finish_auth_if_ready(&mut self) {
        if self.product.auth.is_some()
            && self.product.auth_agent.as_ref().is_some_and(|id| {
                self.product
                    .agents
                    .iter()
                    .any(|agent| &agent.id == id && agent.auth.state == arco_proto::AuthState::Ok)
            })
        {
            self.product.auth = None;
            self.product.auth_agent = None;
            self.product.auth_request = None;
            self.product.auth_shown = false;
        }
    }
    pub(crate) fn auth_focus(&mut self, ui: &mut Ui<'_>) {
        let focused = ui.window_focused();
        #[cfg(windows)]
        self.watch_workspace(ui, focused && !self.product.auth_focused);
        if focused
            && !self.product.auth_focused
            && self.product.auth.is_some()
            && self.product.connected
            && !self
                .product
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::Data("agents", _, _)))
        {
            self.fetch("agents.refresh", json!({}), "agents");
        }
        self.product.auth_focused = focused;
    }
    pub(crate) fn native_has_work(&self) -> bool {
        let core = self
            .core
            .upgrade()
            .is_some_and(|core| core.has_active_work());
        #[cfg(windows)]
        let terminals = self.ssh.has_sessions();
        #[cfg(not(windows))]
        let terminals = false;
        core || terminals || self.pending_delivery()
    }
    pub(crate) fn pending_delivery(&self) -> bool {
        !self.product.pending_sends.is_empty()
            || self
                .product
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::Sent { .. } | Pending::EditQueue { .. }))
            || self.has_deferred_draft_rpcs()
    }
    #[cfg(windows)]
    pub(crate) fn prepare_native_update(&mut self) {
        if let Some(installer) = self.product.pending_update.take() {
            self.begin_shutdown(crate::ExitAction::PrepareUpdate(installer));
        }
    }
    fn cancel_confirmation(&mut self) {
        #[cfg(windows)]
        if self
            .product
            .confirm
            .as_ref()
            .is_some_and(|(method, ..)| *method == "native-update")
            && let Some(installer) = self.product.pending_update.take()
        {
            installer.cancel();
        }
        self.product.confirm = None;
        self.product.confirm_shown = None;
    }
    pub(crate) fn open_link(&mut self, link: &str) {
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_else(|| self.product.cwd.clone());
        self.open_link_at(link, cwd);
    }
    pub(crate) fn open_link_at(&mut self, link: &str, cwd: String) {
        if let Ok(url) = reqwest::Url::parse(link)
            && matches!(url.scheme(), "http" | "https" | "mailto")
        {
            #[cfg(windows)]
            if let Err(error) = crate::shell::open_url(url.as_str()) {
                self.status = error;
            }
            return;
        }
        let Some((path, line)) = crate::document::local_file(link) else {
            return;
        };
        self.show_workspace_at("files", cwd);
        self.read_file(path);
        self.workspace.note_jump = line.map(|line| ("source".into(), line));
    }
    pub(crate) fn rpc(&mut self, method: &'static str, params: Value, pending: Pending) {
        self.product.next += 1;
        let id = self.product.next;
        self.product.pending.insert(id, pending);
        self.dispatch_draft_rpc(id, method, params);
    }
    pub(crate) fn fetch(&mut self, method: &'static str, params: Value, key: &'static str) {
        if method == "app.checkUpdate" {
            self.product.update_checked = true;
        }
        if key == "prefs" {
            self.product.pref_store.begin_read();
        }
        let revision = self.product.revisions.entry(key).or_default();
        *revision += 1;
        let revision = *revision;
        self.rpc(
            method,
            params,
            Pending::Data(key, self.generation, revision),
        );
    }
    /// A broadcast of the whole `key` state is at least as new as any read of it still in flight.
    pub(crate) fn supersede_fetch(&mut self, key: &'static str) {
        *self.product.revisions.entry(key).or_default() += 1;
    }
    /// Reads again what a client that fell behind the event stream may have missed. Preferences
    /// and settings are not reread, so unconfirmed local changes are not overwritten.
    pub(crate) fn resync_global_state(&mut self) {
        self.product.logical = Default::default();
        self.fetch("agents.list", json!({}), "agents");
        self.fetch("projects.list", json!({}), "projects");
        self.fetch("remote.status", json!({}), "remote");
    }
    pub(crate) fn initialize(&mut self) {
        self.fetch("prefs.get", json!({}), "prefs");
        self.fetch("settings.get", json!({}), "settings");
        self.fetch("agents.list", json!({}), "agents");
        self.fetch("projects.list", json!({}), "projects");
        self.refresh_active();
        self.fetch("remote.status", json!({}), "remote");
        #[cfg(windows)]
        self.refresh_voice();
    }
    pub(crate) fn restore_new_target(&mut self) {
        if !self.product.ready {
            return;
        }
        let available: Vec<_> = self.product.usable_agents().collect();
        let agent = available
            .iter()
            .find(|agent| agent.id == self.product.agent)
            .or_else(|| {
                available.iter().find(|agent| {
                    Some(agent.id.as_str()) == self.product.prefs["lastAgent"].as_str()
                })
            })
            .or_else(|| {
                available
                    .iter()
                    .find(|agent| agent.auth.state != arco_proto::AuthState::Required)
            })
            .or_else(|| available.first())
            .map(|agent| agent.id.clone())
            .unwrap_or_default();
        drop(available);
        self.product.agent = agent;
        let version = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == self.product.agent)
            .and_then(|agent| agent.version.as_deref());
        if self.selected.is_empty()
            && !self.product.agent.is_empty()
            && !self.product.new_options.target_matches(
                &self.product.agent,
                &self.product.cwd,
                version,
                self.product.prefs["bypassMemoryScope"] == "global",
            )
        {
            self.load_options(false);
        }
    }
    pub(crate) fn selecting_codex(&self) -> bool {
        self.product.pending.values().any(|pending| {
            matches!(
                pending,
                Pending::EnableCodex { generation, .. } | Pending::SelectCodex { generation, .. }
                    if *generation == self.generation
            )
        })
    }
    pub(crate) fn new_agent_can_send(&self) -> bool {
        !self.selecting_codex()
            && self.product.usable_agents().any(|agent| {
                agent.id == self.product.agent
                    && agent.auth.state != arco_proto::AuthState::Required
            })
    }
    fn new_permission_cwd(&self) -> String {
        if self.product.cwd.is_empty() {
            self.product
                .app_info
                .as_ref()
                .map(|info| format!("{}/scratch", info.data_dir))
                .unwrap_or_default()
        } else {
            self.product.cwd.clone()
        }
    }
    /// Shows `value` for option `id` at once and asks the agent for it; a refusal restores the
    /// value shown before.
    pub(crate) fn change_option(&mut self, id: &str, value: &str) {
        if self.read_only_thread().is_some() {
            return;
        }
        let Some(index) = self.product.options.iter().position(|option| {
            option.id == id && option.choices.iter().any(|choice| choice.value == value)
        }) else {
            return;
        };
        let previous = std::mem::replace(
            &mut self.product.options[index].current_value,
            value.to_owned(),
        );
        let option = self.product.options[index].clone();
        let model = self
            .product
            .options
            .iter()
            .find(|option| option.category == arco_proto::ConfigCategory::Model)
            .map(|option| option.current_value.clone())
            .unwrap_or_default();
        if self.selected.is_empty() {
            if option.category != arco_proto::ConfigCategory::Model {
                let memory = crate::options::remember(
                    &self.product.prefs,
                    &self.product.agent,
                    &self.new_permission_cwd(),
                    &option,
                    value,
                    self.product.new_options.default_value(id),
                    &model,
                );
                self.pref("agentOptions", memory);
            }
            self.product
                .new_options
                .change(&option, value, &self.product.options);
            if option.category == arco_proto::ConfigCategory::Model {
                self.load_options(true);
            }
        } else {
            let Some(thread) = self.product.thread.as_ref() else {
                return;
            };
            let (thread, agent, cwd) = (
                thread.id.clone(),
                thread.agent_id.clone(),
                thread.cwd.clone().unwrap_or_default(),
            );
            let revision = self.product.revisions.entry("options").or_default();
            *revision += 1;
            let revision = *revision;
            self.product
                .option_edits
                .insert((thread.clone(), id.into()), self.product.next + 1);
            self.rpc(
                "threads.setOption",
                json!({"threadId":thread,"optionId":id,"value":value}),
                Pending::Option(OptionChange {
                    thread,
                    agent,
                    cwd,
                    option,
                    value: value.into(),
                    previous,
                    model,
                    generation: self.generation,
                    revision,
                }),
            );
        }
    }
    fn restore_option(&mut self, change: &OptionChange) {
        if let Some(option) =
            self.product.options.iter_mut().find(|option| {
                option.id == change.option.id && option.current_value == change.value
            })
        {
            option.current_value = change.previous.clone();
        }
    }
    pub(crate) fn pref(&mut self, key: &str, value: Value) {
        if key == "unreadCompleted" {
            self.set_unread_map(value);
            return;
        }
        let value = match (key, value.as_f64()) {
            ("chatFontSize", Some(size)) => json!((size.clamp(11., 24.) * 10.).round() / 10.),
            ("uiZoom", Some(zoom)) => json!((zoom.clamp(0.8, 1.5) * 100.).round() / 100.),
            _ => value,
        };
        let mut patch = serde_json::Map::from_iter([(key.to_owned(), value)]);
        if key == "fontScale" {
            patch.insert("chatFontSize".into(), Value::Null);
        }
        for (key, value) in &patch {
            self.product.resize_prefs.remove(key);
            self.product.prefs[key] = value.clone();
        }
        self.product.sidebar_dirty = true;
        self.queue_prefs(patch);
        self.flush_prefs();
        if key == "bypassMemoryScope" {
            self.product.new_options = Default::default();
            if self.selected.is_empty() {
                self.product.replace_options(Vec::new());
            }
            self.restore_new_target();
        }
    }
    pub(crate) fn pane_pref(&mut self, key: &str, value: Value) {
        self.product.prefs[key] = value.clone();
        self.product.resize_prefs.insert(key.into(), value.clone());
        self.queue_prefs(serde_json::Map::from_iter([(key.into(), value)]));
    }
    pub(crate) fn setting(&mut self, key: &str, value: Value) {
        *self.product.revisions.entry("settings").or_default() += 1;
        self.product.settings[key] = value.clone();
        self.product.notices.configure(&self.product.settings);
        self.fetch(
            "settings.update",
            json!({"patch":{(key):value}}),
            "settings-write",
        );
    }
    pub(crate) fn action(&mut self, method: &'static str, params: Value) {
        if method == "agents.authenticate" {
            self.product.auth_agent = params["agentId"].as_str().map(str::to_owned);
            self.product.auth_request = Some(self.product.next + 1);
            self.product.auth = None;
            self.product.auth_shown = false;
        }
        self.rpc(
            method,
            params.clone(),
            Pending::Action {
                method,
                params,
                generation: self.generation,
            },
        );
    }
    pub(crate) fn receive_reply(&mut self, id: u64, value: Value) {
        if self.product.update_auto_request == Some(id) {
            self.product.update_auto_request = None;
        }
        self.discard_draft_rpc(id);
        let Some(pending) = self.product.pending.remove(&id) else {
            return;
        };
        if matches!(
            &pending,
            Pending::ConversationHealth(..) | Pending::ConversationUsage(..)
        ) && !self.product.usage_view.accepts(id)
        {
            return;
        }
        if let Pending::Sent { method, params, .. } = &pending {
            if *method == "conversations.submit" {
                use arco_proto::conversation::{Phase, Receipt};
                let phase = serde_json::from_value::<Receipt>(value.clone())
                    .ok()
                    .filter(|receipt| {
                        !receipt.thread.id.is_empty()
                            && !receipt.op.operation_id.is_empty()
                            && Some(receipt.op.operation_id.as_str())
                                == params["clientMessageId"].as_str()
                    })
                    .map(|receipt| receipt.op.phase);
                match phase {
                    Some(Phase::Confirmed | Phase::Settled) => {}
                    Some(Phase::Possible) => {
                        self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                            "已提交，等待模型确认"
                        } else {
                            "Submitted, awaiting confirmation"
                        }
                        .into();
                    }
                    Some(Phase::Rejected | Phase::Cancelled) => {
                        self.product.pending.insert(id, pending);
                        self.reject_reply(
                            id,
                            "rejected".into(),
                            "Rejected delivery. Open Usage on the desktop to choose a member."
                                .into(),
                        );
                        return;
                    }
                    _ => {
                        self.product.pending.insert(id, pending);
                        self.reject_reply(id,"delivery_unknown".into(),"Uncertain delivery. Open Usage on the desktop to review native history.".into());
                        return;
                    }
                }
            }
            let valid = if matches!(*method, "threads.start" | "conversations.submit") {
                serde_json::from_value::<ThreadSummary>(value["thread"].clone())
                    .is_ok_and(|thread| !thread.id.is_empty())
            } else {
                value.is_object()
            };
            if !valid {
                self.product.pending.insert(id, pending);
                self.reject_reply(id, "delivery_unknown".into(), "The server returned an invalid send receipt. Check delivery before sending again.".into());
                return;
            }
        }
        match pending {
            Pending::RecoveredBody(id) => {
                self.request_bindings(vec![id.clone()]);
                if self.selected == id {
                    self.request_past();
                }
                if self.drafts.get(&id).is_none_or(String::is_empty)
                    && self
                        .product
                        .attachments
                        .get(&id)
                        .is_none_or(|parts| parts.is_empty())
                {
                    let context = value["context"].as_str().map(str::to_owned);
                    let blocks = if value.is_array() {
                        value
                    } else {
                        value["content"].clone()
                    };
                    if let Ok(body) = serde_json::from_value::<Vec<ContentBlock>>(blocks) {
                        self.restore_held_body(&id, body, context);
                        self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                            "已恢复到草稿，请先核对目标和历史记录。"
                        } else {
                            "Restored to draft only. Check the destination before sending."
                        }
                        .into();
                    }
                } else {
                    self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                        "请先保存当前草稿，暂存消息仍可恢复。"
                    } else {
                        "Save the current draft first. Held content is still available."
                    }
                    .into();
                }
            }
            Pending::ReservationStatus(id, generation) => {
                if generation == self.generation
                    && let Some(s) = self.product.routes.get_mut(&id)
                {
                    s.phase = value["phase"].as_str().unwrap_or_default().to_owned();
                }
            }
            Pending::ConversationHealth(id, generation) => {
                if self.selected == id && self.generation == generation {
                    if value["status"] == "ready" {
                        self.rpc(
                            "conversations.usage",
                            json!({"threadId":id}),
                            Pending::ConversationUsage(id, generation),
                        );
                    } else {
                        self.product.conversation_usage = Some((id, value));
                    }
                }
            }
            Pending::Bindings(ids) => {
                for id in ids {
                    self.product.logical.requested.remove(&id);
                }
                if let Ok(groups) =
                    serde_json::from_value::<Vec<arco_proto::conversation::Binding>>(value)
                {
                    for group in groups {
                        self.product.logical.apply(group);
                    }
                    self.product.sidebar_dirty = true;
                }
            }
            Pending::Past(id, generation) => {
                if id == self.selected && generation == self.generation {
                    self.product.past.pending = false;
                    let empty = value.is_null();
                    if let Ok(page) =
                        serde_json::from_value::<arco_proto::conversation::TimelinePage>(value)
                    {
                        let zh = assets::language(&self.product.prefs).starts_with("zh");
                        self.product.past.extend(page, zh);
                    } else if self.product.past.rebuilding && empty {
                        self.product.past = Default::default();
                    }
                }
            }
            Pending::RestoreLast(saved) => {
                let target = value
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or(saved);
                self.finish_restore(target);
            }
            Pending::ActiveMember(id, generation) => {
                if id == self.selected && generation == self.generation {
                    self.product.inactive_route = value
                        .as_str()
                        .filter(|dest| *dest != id)
                        .map(|dest| (id, dest.to_owned()));
                }
            }
            Pending::ConversationUsage(id, generation) => {
                if self.selected == id && self.generation == generation {
                    self.product.inactive_route = value["active"]
                        .as_str()
                        .filter(|dest| *dest != id)
                        .map(|dest| (id.clone(), dest.to_owned()));
                    self.product.policy_fields = ["warning", "limit"].map(|field| {
                        value[field]
                            .as_u64()
                            .map(|n| n.to_string())
                            .unwrap_or_default()
                    });
                    if value["warnNow"] == true {
                        self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                            "会话或模型用量已达到提醒值"
                        } else {
                            "Conversation or model token warning threshold reached"
                        }
                        .into();
                    }
                    self.product.conversation_usage = Some((id, value));
                }
            }
            Pending::SwitchTargets(request) => {
                let state = &mut self.product.switch_menu;
                if state.request == request
                    && state.owner == self.selected
                    && state.generation == self.generation
                {
                    state.loading = false;
                    match serde_json::from_value(value) {
                        Ok(models) => state.targets = models,
                        Err(e) => state.error = e.to_string(),
                    }
                }
            }
            Pending::PrepareSwitch(request) => {
                let state = &mut self.product.switch_menu;
                if state.request == request
                    && state.owner == self.selected
                    && state.generation == self.generation
                {
                    self.request_switch_targets(None);
                }
            }
            Pending::SlashCatalog(epoch) => {
                let state = &mut self.product.completions;
                if state.epoch == epoch {
                    state.fetching_commands = false;
                    if value["targets"].is_array() {
                        state.targets =
                            serde_json::from_value(value["targets"].clone()).unwrap_or_default();
                        state.targets_loaded = true;
                    }
                    state.commands =
                        Some(serde_json::from_value(value["commands"].clone()).unwrap_or_default());
                    state.dirty = true;
                }
            }
            Pending::LoadTargets(epoch) => {
                if self.product.completions.epoch == epoch {
                    self.product.completions.epoch_models = None;
                    self.product.completions.dirty = true;
                }
            }
            Pending::ConversationPage(id, generation) => {
                if self.selected == id
                    && self.generation == generation
                    && let Some((owner, data)) = &mut self.product.conversation_usage
                    && owner == &id
                {
                    data["page"] = value;
                }
            }
            Pending::Models(epoch) => {
                let state = &mut self.product.completions;
                if state.epoch == epoch {
                    state.models = serde_json::from_value(value).ok();
                    state.dirty = true;
                }
            }
            Pending::RoutePreview(thread, params) => {
                if let Some(selection) = self.product.routes.get_mut(&thread)
                    && json!(selection.target) == params["target"]
                {
                    selection.allow_access = false;
                    selection.allow_transfer = false;
                    selection.approved_sources.clear();
                    selection.review_opened = false;
                    selection.preview = serde_json::from_value(value).ok().map(|v| (params, v));
                }
            }
            Pending::WorkspaceFiles { cwd, read } => {
                self.workspace_files_reply(&cwd, read, Ok(value))
            }
            Pending::Completion {
                epoch,
                request,
                files,
            } => self.completion_reply(epoch, request, files, Ok(value)),
            Pending::SideQuestion { thread, index, id } => {
                self.side_reply(&thread, index, id, Ok(value))
            }
            Pending::History { epoch, dry_run } => self.history_receipt(epoch, dry_run, Ok(value)),
            Pending::Child { epoch, read } => self.child_reply(epoch, read, value),
            Pending::ReviewNote {
                stage,
                generation,
                text,
                selection,
            } => {
                self.stage_review(stage, &value);
                self.workspace_note_reply(generation, text, selection, value);
            }
            #[cfg(windows)]
            Pending::VoiceModel { id, install } => {
                self.product.voice = value;
                if install && self.product.voice["activeModelId"] != id {
                    let mut settings = self.product.settings["voice"].clone();
                    if !settings.is_object() {
                        settings = json!({});
                    }
                    settings["modelId"] = json!(id);
                    self.setting("voice", settings);
                }
            }
            Pending::Preferences(write) => self.preferences_written(write),
            Pending::Unread {
                requested,
                remaining,
                started,
                epoch,
            } => self.receive_unread(requested, remaining, started, epoch, value),
            Pending::Active { started, request } => {
                if self.product.revisions.get("active") != Some(&request) {
                    return;
                }
                match serde_json::from_value::<arco_proto::rpc::ThreadsListResult>(value) {
                    Ok(result) => self.upsert_page(result.threads, started),
                    Err(error) => self.status = error.to_string(),
                }
            }
            Pending::Worktrees(path) => {
                if !self.finish_worktree_request(&path, id) {
                    return;
                }
                match serde_json::from_value(value) {
                    Ok(result) => {
                        self.product.worktrees.replace(&path, id, result);
                    }
                    Err(_) => {
                        self.product.worktrees.failed(&path);
                    }
                }
                self.product.sidebar_dirty = true;
                self.pump_worktrees();
            }
            Pending::GitBranches(cwd) => self.git_branches_reply(cwd, Ok(value)),
            Pending::CreateWorktree { cwd, generation } => {
                self.worktree_created(cwd, generation, Ok(value))
            }
            Pending::Page {
                scope,
                revision,
                started,
            } => self.receive_page(scope, revision, started, value),
            Pending::EnableCodex {
                profile,
                generation,
            } => {
                self.fetch("settings.get", json!({}), "settings");
                self.rpc(
                    "agents.list",
                    json!({}),
                    Pending::SelectCodex {
                        profile,
                        generation,
                    },
                );
            }
            Pending::SelectCodex {
                profile,
                generation,
            } => {
                if generation != self.generation || !self.selected.is_empty() {
                    return;
                }
                let info = serde_json::from_value::<Vec<AgentInfo>>(value["agents"].clone())
                    .ok()
                    .and_then(|agents| agents.into_iter().find(|a| a.id == profile));
                let Some(info) = info else {
                    self.report(format!("Codex · {}", assets::t("composer.unavailable")));
                    return;
                };
                if let Some(entry) = self.product.agents.iter_mut().find(|a| a.id == profile) {
                    *entry = info;
                } else {
                    self.product.agents.push(info);
                }
                self.product.sidebar_dirty = true;
                if self
                    .product
                    .usable_agents()
                    .any(|agent| agent.id == profile)
                {
                    self.select_new_agent(profile);
                } else {
                    let error = self
                        .product
                        .agents
                        .iter()
                        .find(|a| a.id == profile)
                        .and_then(|a| a.error.clone())
                        .unwrap_or_else(|| {
                            format!("Codex · {}", assets::t("composer.unavailable"))
                        });
                    self.report(error);
                }
            }
            Pending::Option(change) => {
                let key = (change.thread.clone(), change.option.id.clone());
                if self.product.option_edits.get(&key) != Some(&id) {
                    return;
                }
                self.product.option_edits.remove(&key);
                let current =
                    change.generation == self.generation && change.thread == self.selected;
                let result = match serde_json::from_value::<arco_proto::rpc::OptionsResult>(value) {
                    Ok(result) => result,
                    Err(error) => {
                        if current {
                            self.restore_option(&change);
                            self.status = error.to_string();
                        }
                        return;
                    }
                };
                let applied = result.options.iter().any(|option| {
                    option.id == change.option.id && option.current_value == change.value
                });
                if current && self.product.revisions.get("options") == Some(&change.revision) {
                    self.product.replace_options(result.options);
                } else if current && !applied {
                    self.restore_option(&change);
                }
                if applied && change.option.category != arco_proto::ConfigCategory::Mode {
                    let model = if change.option.category == arco_proto::ConfigCategory::Model {
                        change.value.as_str()
                    } else {
                        change.model.as_str()
                    };
                    let memory = crate::options::remember(
                        &self.product.prefs,
                        &change.agent,
                        &change.cwd,
                        &change.option,
                        &change.value,
                        None,
                        model,
                    );
                    self.pref("agentOptions", memory);
                } else if !applied && current {
                    self.status = assets::text(&self.product.prefs, "composer.modelUnavailable");
                }
            }
            Pending::Context {
                generation,
                snapshot,
                old_line,
                new_line,
                count,
            } => {
                if generation != self.workspace.detail_revision {
                    return;
                }
                self.workspace.context_pending = false;
                let result = (|| {
                    let mut review = serde_json::from_value::<arco_proto::rpc::GitReviewResult>(
                        self.workspace.review.clone(),
                    )
                    .map_err(|error| error.to_string())?;
                    let rows: Vec<arco_proto::rpc::GitReviewRow> =
                        serde_json::from_value(value).map_err(|error| error.to_string())?;
                    let inserted_texts = rows.iter().map(|row| row.text.clone()).collect();
                    if review.snapshot != snapshot {
                        return Err("The diff changed. Reload it before expanding context.".into());
                    }
                    crate::workspace::expand_context(&mut review, old_line, new_line, count, rows)?;
                    self.workspace.code.inserted(inserted_texts);
                    self.workspace.context_rows += count as usize;
                    self.workspace.review = json!(review);
                    self.workspace.index_gaps();
                    Ok::<_, String>(())
                })();
                if let Err(error) = result {
                    self.workspace.error = error;
                }
            }
            Pending::Action {
                method,
                generation,
                params,
            } => match method {
                "conversations.chooseRoute" | "conversations.acknowledgeUnknown" => {
                    if let Some(owner) = params["threadId"].as_str() {
                        let chosen = params["chosenThreadId"].as_str().unwrap_or(owner);
                        self.request_bindings(vec![owner.to_owned(), chosen.to_owned()]);
                        if self.generation == generation && self.selected == owner {
                            if chosen == owner {
                                self.reopen();
                            } else {
                                self.open(chosen.to_owned());
                            }
                        }
                    }
                }
                "threads.fork" => {
                    match serde_json::from_value::<arco_proto::rpc::ThreadResult>(value) {
                        Ok(result) => {
                            let id = result.thread.id.clone();
                            self.upsert(vec![result.thread]);
                            if generation == self.generation {
                                self.open(id);
                            }
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
                "agents.authenticate" => {
                    if self.product.auth_request != Some(id) {
                        return;
                    }
                    match serde_json::from_value::<arco_proto::rpc::AuthenticateResult>(value) {
                        Ok(auth) => {
                            if let Some(url) = &auth.url {
                                self.open_link(url);
                            }
                            self.product.auth = Some(auth);
                            self.fetch("agents.refresh", json!({}), "agents");
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
                "remote.revokeDevice" => self.fetch("remote.status", json!({}), "remote"),
                "threads.update" | "threads.acknowledgeFailure" => {
                    if let Ok(result) =
                        serde_json::from_value::<arco_proto::rpc::ThreadResult>(value)
                    {
                        self.upsert(vec![result.thread]);
                    }
                }
                _ => {}
            },
            Pending::Tool {
                generation,
                id,
                ordinal,
                revision,
            } => {
                if generation != self.generation {
                    return;
                }
                if self
                    .timeline
                    .tools
                    .get(&id)
                    .is_none_or(|tool| tool.revision != revision)
                {
                    self.product.tool_loads.insert(
                        id,
                        ToolLoad::Failed("工具内容已更新，请重试读取完整输出。".into()),
                    );
                    return;
                }
                match serde_json::from_value::<arco_proto::rpc::ThreadItemsResult>(value) {
                    Ok(page) => {
                        if let Some(item) = page.items.into_iter().find(|item| {
                            item.id == id
                                && item.ordinal == ordinal
                                && matches!(&item.kind, arco_proto::ItemKind::ToolCall(_))
                        }) {
                            self.set_item(item);
                            self.product.tool_loads.remove(&id);
                        } else {
                            self.product.tool_loads.insert(id,ToolLoad::Failed("The tool output no longer matches this history snapshot. Reopen the conversation.".into()));
                        }
                    }
                    Err(error) => {
                        self.product
                            .tool_loads
                            .insert(id, ToolLoad::Failed(error.to_string()));
                    }
                }
            }
            Pending::Sent {
                thread,
                text,
                attachments,
                reviews,
                replies,
                method,
                params,
                generation,
            } => {
                self.product.recovered_blocks.remove(&thread);
                self.product.recovered_context.remove(&thread);
                if self.drafts.get(&thread) == Some(&text) {
                    self.drafts.remove(&thread);
                }
                // Only what was sent leaves: an attachment added while waiting stays for the next.
                if let Some(current) = self.product.attachments.get_mut(&thread) {
                    for sent in &attachments {
                        if let Some(at) = current.iter().position(|part| part == sent) {
                            current.remove(at);
                        }
                    }
                    if current.is_empty() {
                        self.product.attachments.remove(&thread);
                    }
                }
                if let Some(current) = self.product.reviews.get_mut(&thread) {
                    let sent: HashSet<_> = reviews.iter().map(|note| &note.note.id).collect();
                    current.retain(|note| !sent.contains(&note.note.id));
                }
                if let Some(current) = self.product.replies.get_mut(&thread) {
                    let sent: HashMap<_, _> =
                        replies.iter().map(|reply| (&reply.id, reply)).collect();
                    current.retain(|reply| sent.get(&reply.id).is_none_or(|sent| *sent != reply));
                }
                if let Some(receipt) = params["clientMessageId"].as_str() {
                    self.product.review_receipts.remove(receipt);
                }
                self.product.pending_sends.remove(&thread);
                self.product.recovery.remove(&thread);
                self.mark_draft(&thread);
                if method == "conversations.submit" {
                    self.product.routes.remove(&thread);
                    if let Ok(summary) =
                        serde_json::from_value::<ThreadSummary>(value["thread"].clone())
                    {
                        self.upsert(vec![summary.clone()]);
                        self.request_bindings(vec![thread.clone(), summary.id.clone()]);
                        if self.generation == generation && self.selected == thread {
                            if summary.id == self.selected {
                                self.reopen();
                            } else {
                                self.open(summary.id);
                            }
                        }
                    }
                }
                if method == "threads.start" {
                    self.product.routes.remove(&thread);
                    self.product.new_worktree.started(params["cwd"].as_str());
                    if let Ok(summary) =
                        serde_json::from_value::<ThreadSummary>(value["thread"].clone())
                    {
                        self.upsert(vec![summary.clone()]);
                        if self.generation == generation {
                            self.open(summary.id);
                        }
                    }
                }
            }
            Pending::Attachment {
                thread,
                path,
                inline_images,
            } => {
                let preview =
                    match serde_json::from_value::<arco_proto::rpc::WorkspaceFileResult>(value) {
                        Ok(preview) => preview,
                        Err(error) => {
                            self.status = error.to_string();
                            self.attach_path_hint(&thread, &path);
                            return;
                        }
                    };
                let part = match preview.content {
                    arco_proto::rpc::FilePreviewContent::Image { mime_type, base64 }
                        if inline_images =>
                    {
                        ContentBlock::Image {
                            mime_type,
                            data: Some(base64),
                            uri: None,
                        }
                    }
                    _ => {
                        self.attach_path_hint(&thread, &path);
                        return;
                    }
                };
                self.product
                    .attachments
                    .entry(thread.clone())
                    .or_default()
                    .push(part);
                self.mark_draft(&thread);
            }
            Pending::EditQueue {
                thread, content, ..
            } => self.restore_draft(&thread, content),
            #[cfg(windows)]
            Pending::Voice {
                epoch,
                operation,
                cleanup,
            } => self.voice_reply(epoch, operation, cleanup, Ok(value)),
            Pending::InlineImage(key) => self
                .inline_images
                .finish(key, serde_json::from_value(value).ok()),
            Pending::Blame { generation, epoch } => self.blame_reply(generation, epoch, value),
            Pending::Data(key, generation, revision) => {
                crate::startup_trace::step(format_args!("apply {key}"));
                if !matches!(key, "ignore" | "action" | "settings-write")
                    && self.product.revisions.get(key) != Some(&revision)
                {
                    return;
                }
                if matches!(key, "options" | "mentions" | "find" | "raw")
                    && generation != self.generation
                {
                    return;
                }
                match key {
                    "prefs" => {
                        self.receive_preferences(value["prefs"].clone());
                        self.product
                            .notices
                            .rebuild(&self.catalog, &self.product.prefs);
                        self.product.ready = true;
                        self.product.sidebar_dirty = true;
                        if !self.product.new_options.has_target() {
                            self.product.cwd = self.product.prefs["lastProject"]
                                .as_str()
                                .unwrap_or("")
                                .to_owned();
                        }
                        self.restore_new_target();
                        self.restore_unread();
                        self.refresh();
                    }
                    "settings" => {
                        if self.product.settings["agents"] != value["agents"] {
                            self.product.codex_profiles = Default::default();
                        }
                        self.product.settings = value;
                        self.product.notices.configure(&self.product.settings);
                        self.product.sidebar_dirty = true;
                        self.restore_new_target();
                    }
                    "settings-custom" => self.custom_agents_saved(value),
                    "settings-write" => {
                        self.codex_manager.rescan();
                        self.fetch("settings.get", json!({}), "settings");
                        if self.product.settings_page.as_deref() == Some("agents") {
                            self.fetch("agents.list", json!({}), "agents");
                        }
                        #[cfg(windows)]
                        self.refresh_voice();
                    }
                    "agents" => {
                        self.product.agents =
                            serde_json::from_value(value["agents"].clone()).unwrap_or_default();
                        self.product.sidebar_dirty = true;
                        self.restore_new_target();
                        self.finish_auth_if_ready();
                    }
                    "projects" => {
                        self.replace_projects(
                            serde_json::from_value(value["projects"].clone()).unwrap_or_default(),
                        );
                    }
                    "children" => {
                        if let Ok(threads) = serde_json::from_value(value["threads"].clone()) {
                            self.upsert(threads);
                        }
                    }
                    "options" => {
                        let mut result = match serde_json::from_value::<
                            arco_proto::rpc::AgentOptionsResult,
                        >(value)
                        {
                            Ok(result) => result,
                            Err(error) => {
                                self.product
                                    .new_options
                                    .failed_with(&mut self.product.options, error.to_string());
                                self.status = error.to_string();
                                return;
                            }
                        };
                        let was_model =
                            self.product.new_options.loading_model() && self.selected.is_empty();
                        let unconfirmed = was_model
                            && (result.needs_session
                                || !result.options.iter().any(|option| {
                                    option.category == arco_proto::ConfigCategory::Model
                                }));
                        if !self.selected.is_empty() {
                            if result.options.is_empty() && !self.product.options.is_empty() {
                                return;
                            }
                            if let Some(saved) =
                                self.product.thread.as_ref().and_then(|t| t.model.as_ref())
                                && let Some(model) = result.options.iter_mut().find(|option| {
                                    option.category == arco_proto::ConfigCategory::Model
                                        && option
                                            .choices
                                            .iter()
                                            .any(|choice| &choice.value == saved)
                                })
                            {
                                model.current_value.clone_from(saved);
                            }
                        }
                        if !unconfirmed {
                            self.product.replace_options(result.options);
                        }
                        self.product.commands = result.commands;
                        self.invalidate_completions();
                        if self.selected.is_empty() {
                            let permission_cwd = self.new_permission_cwd();
                            let accepted = self.product.new_options.accept(
                                &self.product.prefs,
                                &self.product.agent,
                                &permission_cwd,
                                &mut self.product.options,
                                result.needs_session || unconfirmed,
                            );
                            match accepted {
                                crate::options::Accepted::LoadModel => self.load_options(false),
                                crate::options::Accepted::ModelUnavailable => {
                                    self.status = assets::text(
                                        &self.product.prefs,
                                        "composer.modelUnavailable",
                                    )
                                }
                                crate::options::Accepted::Ready => {
                                    if was_model
                                        && let Some(option) = self
                                            .product
                                            .options
                                            .iter()
                                            .find(|option| {
                                                option.category == arco_proto::ConfigCategory::Model
                                                    && self
                                                        .product
                                                        .new_options
                                                        .selected
                                                        .contains_key(&option.id)
                                            })
                                            .cloned()
                                    {
                                        let memory = crate::options::remember(
                                            &self.product.prefs,
                                            &self.product.agent,
                                            &permission_cwd,
                                            &option,
                                            &option.current_value,
                                            self.product.new_options.default_value(&option.id),
                                            &option.current_value,
                                        );
                                        self.pref("agentOptions", memory);
                                    }
                                }
                            }
                        }
                    }
                    "mentions" => {
                        self.product.mentions =
                            serde_json::from_value(value["targets"].clone()).unwrap_or_default()
                    }
                    "search" => {
                        self.product.search.waiting = false;
                        if let Ok(result) = serde_json::from_value(value) {
                            self.product.search.receive(result);
                        }
                    }
                    "search-item" if generation == self.generation => {
                        if let Some((item, needle)) = self.search_jump.take()
                            && let Some(ordinal) = value["matches"]
                                .as_array()
                                .and_then(|rows| rows.iter().find(|r| r["itemId"] == item))
                                .and_then(|r| r["ordinal"].as_u64())
                        {
                            self.reveal_search_item(ordinal, &needle);
                        }
                    }
                    "find" => {
                        self.product.find_total = value["matches"]
                            .as_array()
                            .map_or(0, |matches| matches.iter().map(find_count).sum());
                        self.product.find_results = value;
                        self.product.find_at = 0;
                        self.find_target();
                    }
                    "remote" => self.product.remote = value,
                    "pairing" => {
                        // The core does not announce a new code; later remote updates clear
                        // this when the code is used, replaced or the address changes.
                        if self.product.remote.is_object() {
                            self.product.remote["pairingExpiresAt"] = value["expiresAt"].clone();
                        }
                        self.product.pairing = value;
                    }
                    "update" => {
                        let progress = self.product.update["progress"].clone();
                        self.product.update = value;
                        if !progress.is_null() {
                            self.product.update["progress"] = progress;
                        }
                        if self.product.update["available"] == true && self.status.is_empty() {
                            self.status = assets::t("update.availableToast").replace(
                                "{version}",
                                &format!(
                                    "v{}",
                                    self.product.update["latestVersion"].as_str().unwrap_or("")
                                ),
                            );
                        }
                    }
                    "voice" => {
                        self.product.voice = value;
                        #[cfg(windows)]
                        if self.voice.refresh_again {
                            self.refresh_voice();
                        }
                    }
                    "voice-install" => {
                        let model = self.product.fields.remove("voice:installModel");
                        self.product.voice = value;
                        if let Some(model) = model.filter(|id| {
                            self.product.voice["activeModelId"].as_str() != Some(id.as_str())
                        }) {
                            let mut voice = self.product.settings["voice"].clone();
                            if !voice.is_object() {
                                voice = json!({});
                            }
                            voice["modelId"] = json!(model);
                            self.setting("voice", voice);
                        }
                    }
                    "raw" => {
                        match serde_json::from_value::<arco_proto::rpc::ThreadRawResult>(value) {
                            Ok(result) => self.product.raw.receive(result),
                            Err(error) => {
                                self.product.raw.loading = false;
                                self.product.raw.dirty = false;
                                self.status = error.to_string();
                            }
                        }
                    }
                    "action" => {}
                    "shutdown" => self.product.confirm = Some(("quit", json!({}), String::new())),
                    _ if key.starts_with("workspace:") => {
                        self.workspace_reply(key, generation, value)
                    }
                    _ => {}
                }
            }
        }
    }
    pub(crate) fn reject_reply(&mut self, id: u64, code: String, message: String) {
        self.discard_draft_rpc(id);
        if self.product.update_auto_request == Some(id) {
            self.product.update_auto_request = None;
            self.product.pending.remove(&id);
            return;
        }
        if let Some(pending) = self.product.pending.remove(&id) {
            if let Pending::Bindings(ids) = &pending {
                for id in ids {
                    self.product.logical.requested.remove(id);
                }
                return;
            }
            if let Pending::Past(id, generation) = &pending {
                if *id == self.selected && *generation == self.generation {
                    self.product.past.pending = false;
                    if message == "Timeline changed" && !self.product.past.rebuilding {
                        // Keep the current rows visible until a replacement arrives.
                        self.product.past.rebuilding = true;
                        self.request_past();
                    } else {
                        self.product.past.failed = true;
                    }
                }
                return;
            }
            if let Pending::RestoreLast(id) = &pending {
                self.finish_restore(id.clone());
                return;
            }
            if matches!(pending, Pending::ActiveMember(..)) {
                return;
            }
            let affected = match &pending {
                Pending::Sent { thread, .. } | Pending::RoutePreview(thread, _) => {
                    thread == &self.selected
                }
                _ => false,
            };
            if affected
                && code != "delivery_unknown"
                && (message.contains("Open Usage") || message.contains("reservation in Usage"))
            {
                self.show_route_resolution();
            }
            if let Pending::ConversationHealth(thread, generation)
            | Pending::ConversationUsage(thread, generation) = &pending
            {
                if thread == &self.selected
                    && *generation == self.generation
                    && self.product.usage_view.accepts(id)
                {
                    self.product.usage_view.error = message;
                }
                return;
            }
            if matches!(&pending, Pending::ReservationStatus(..)) {
                return;
            }
            if let Pending::SwitchTargets(request) | Pending::PrepareSwitch(request) = &pending {
                let state = &mut self.product.switch_menu;
                if state.request == *request
                    && state.generation == self.generation
                    && state.owner == self.selected
                {
                    state.loading = false;
                    state.error = message;
                }
                return;
            }
            if let Pending::SlashCatalog(epoch) = &pending {
                let state = &mut self.product.completions;
                if state.epoch == *epoch {
                    state.fetching_commands = false;
                    state.commands = Some(Vec::new());
                    state.error_commands = message;
                    state.dirty = true;
                }
                return;
            }
            if let Pending::Models(epoch) = &pending {
                let state = &mut self.product.completions;
                if state.epoch == *epoch {
                    state.models = Some(Vec::new());
                    state.dirty = true;
                }
                return;
            }
            if matches!(
                &pending,
                Pending::Action {
                    method: "agents.authenticate",
                    ..
                }
            ) && self.product.auth_request != Some(id)
            {
                return;
            }
            if let Pending::WorkspaceFiles { cwd, read } = pending {
                self.workspace_files_reply(&cwd, read, Err(message));
                return;
            }
            if let Pending::Completion {
                epoch,
                request,
                files,
            } = pending
            {
                self.completion_reply(epoch, request, files, Err(message));
                return;
            }
            if let Pending::SideQuestion { thread, index, id } = pending {
                self.side_reply(&thread, index, id, Err(message));
                return;
            }
            if let Pending::History { epoch, dry_run } = pending {
                self.history_receipt(epoch, dry_run, Err((code, message)));
                return;
            }
            if let Pending::Child { epoch, read } = pending {
                self.child_rejected(epoch, read, &code, message);
                return;
            }
            #[cfg(windows)]
            if let Pending::Voice {
                epoch,
                operation,
                cleanup,
            } = pending
            {
                self.voice_reply(epoch, operation, cleanup, Err(message));
                return;
            }
            if let Pending::ReviewNote { generation, .. } = &pending {
                if *generation == self.workspace.detail_revision {
                    self.workspace.note_blocked =
                        message.contains("snapshot changed") || message.contains("diff changed");
                    self.workspace.error = message;
                }
                return;
            }
            if let Pending::Preferences(write) = pending {
                self.preferences_rejected(write, message);
                return;
            }
            if let Pending::Worktrees(path) = pending {
                // A failure keeps what an earlier answer said; the next new conversation or menu
                // asks again.
                if !self.finish_worktree_request(&path, id) {
                    return;
                }
                self.product.worktrees.failed(&path);
                self.pump_worktrees();
                return;
            }
            if let Pending::GitBranches(cwd) = pending {
                self.git_branches_reply(cwd, Err(message));
                return;
            }
            if let Pending::CreateWorktree { cwd, generation } = pending {
                self.worktree_created(cwd, generation, Err(message));
                return;
            }
            if let Pending::Page {
                scope, revision, ..
            } = &pending
            {
                let Some(page) = self
                    .product
                    .pages
                    .get_mut(scope)
                    .filter(|page| page.revision == *revision)
                else {
                    return;
                };
                page.pending = false;
                self.product.sidebar_dirty = true;
            }
            if let Pending::Option(change) = &pending {
                let key = (change.thread.clone(), change.option.id.clone());
                if self.product.option_edits.get(&key) != Some(&id) {
                    return;
                }
                self.product.option_edits.remove(&key);
                if change.generation == self.generation && change.thread == self.selected {
                    self.restore_option(change);
                    self.status = if code == "not_resumable" {
                        assets::t("composer.readOnly").to_owned()
                    } else {
                        message
                    };
                }
                return;
            }
            if let Pending::Attachment { thread, path, .. } = &pending {
                self.attach_path_hint(thread, path);
                self.status = message;
                return;
            }
            if let Pending::InlineImage(key) = &pending {
                self.inline_images.failed(
                    key.clone(),
                    matches!(code.as_str(), "busy" | "disconnected" | "delivery_unknown"),
                );
                return;
            }
            if let Pending::Blame { generation, epoch } = &pending {
                if *generation == self.workspace.detail_revision
                    && *epoch == self.workspace.blame.epoch
                {
                    self.workspace.blame.fail(message);
                }
                return;
            }
            if let Pending::Context { generation, .. } = &pending {
                if *generation != self.workspace.detail_revision {
                    return;
                }
                self.workspace.context_pending = false;
                self.workspace.error = message;
                return;
            }
            if let Pending::Action { method, params, .. } = &pending
                && code == "background_work"
                && matches!(*method, "threads.detach" | "app.installUpdate")
            {
                let mut forced = params.clone();
                forced["force"] = json!(true);
                self.product.confirm = Some((*method, forced, message));
                return;
            }
            if let Pending::Tool { generation, id, .. } = &pending {
                if *generation != self.generation {
                    return;
                }
                self.product
                    .tool_loads
                    .insert(id.clone(), ToolLoad::Failed(message.clone()));
            }
            if let Pending::Data(key, generation, revision) = &pending {
                if !matches!(*key, "ignore" | "action" | "settings-write")
                    && self.product.revisions.get(key) != Some(revision)
                {
                    return;
                }
                if *key == "search" {
                    self.product.search.waiting = false;
                }
                if *key == "search-item" && *generation == self.generation {
                    self.search_jump = None;
                }
                if *key == "settings-custom" {
                    self.custom_agents_failed();
                }
                if *key == "prefs" {
                    self.preferences_read_failed();
                }
                if key.starts_with("workspace:") {
                    if *generation == self.workspace.request_revision(key) {
                        match *key {
                            "workspace:status" => self.workspace_files_status_failed(message),
                            "workspace:log" => self.workspace.log.fail(message),
                            "workspace:find-commit" => {
                                self.workspace.find_pending = false;
                                self.workspace.find_error = message;
                            }
                            _ => self.workspace.error = message,
                        }
                    }
                    return;
                }
                if matches!(*key, "options" | "mentions" | "find" | "raw")
                    && *generation != self.generation
                {
                    return;
                }
                if *key == "voice" {
                    self.product.voice = json!({"error":message});
                    #[cfg(windows)]
                    if self.voice.refresh_again {
                        self.refresh_voice();
                    }
                    return;
                }
                if *key == "raw" {
                    self.product.raw.loading = false;
                    self.product.raw.dirty = false;
                }
                if *key == "options" && self.selected.is_empty() {
                    self.product
                        .new_options
                        .failed_with(&mut self.product.options, message.clone());
                }
                if *key == "settings-write" && self.product.connected {
                    self.fetch("settings.get", json!({}), "settings");
                }
            }
            if let Pending::EditQueue {
                thread, content, ..
            } = pending
            {
                self.mark_draft(&thread);
                if code == "delivery_unknown" {
                    self.restore_draft(&thread, content);
                    self.status = assets::t("composer.editQueuedUnknown").to_owned();
                    return;
                }
            } else if let Pending::Sent {
                thread,
                method,
                params,
                ..
            } = pending
            {
                self.product.pending_sends.remove(&thread);
                if method == "conversations.submit"
                    && let Some(s) = self.product.routes.get_mut(&thread)
                {
                    s.preview = None;
                    s.allow_access = false;
                    s.allow_transfer = false;
                    s.approved_sources.clear();
                    s.approved = false;
                }
                self.mark_draft(&thread);
                if method == "conversations.submit"
                    && message == "Review refreshed context before sending"
                {
                    let mut updated = params.clone();
                    for key in [
                        "allowAccessChange",
                        "allowTransfer",
                        "approvedSources",
                        "approval",
                        "handoff",
                        "clientMessageId",
                    ] {
                        if let Some(map) = updated.as_object_mut() {
                            map.remove(key);
                        }
                    }
                    let review = Pending::RoutePreview(thread.clone(), updated.clone());
                    updated["clientMessageId"] = json!(uuid::Uuid::new_v4().to_string());
                    self.rpc("conversations.preview", updated, review);
                }
                if code == "delivery_unknown"
                    || (method == "conversations.submit"
                        && params["recoverOnly"] == true
                        && code != "rejected")
                {
                    self.product.recovery.insert(thread, (method, params));
                } else if let Some(receipt) = params["clientMessageId"].as_str() {
                    self.product.review_receipts.remove(receipt);
                }
            }
        }
        self.status = if assets::language(&self.product.prefs).starts_with("zh") {
            match message.as_str() {
                s if s.starts_with("Inactive conversation member") => {
                    "此会话已切换到其他模型，请前往当前会话。".into()
                }
                s if s.starts_with("Uncertain delivery") => {
                    "消息送达状态未知，请在用量面板核对历史。".into()
                }
                s if s.starts_with("Rejected delivery") => {
                    "发送被拒绝，请在用量面板选择会话。".into()
                }
                s if s.starts_with("Recover the earlier reservation") => {
                    "请先在用量面板处理上次暂存的预约。".into()
                }
                s if s.starts_with("Native send completed") => {
                    "原生消息可能已送达，回执保存失败。请先核对历史，切勿重复发送。".into()
                }
                s if s.starts_with("A managed delivery") => "正在等待上一条消息的回执。".into(),
                _ => message,
            }
        } else {
            message
        };
    }
    pub(crate) fn upsert(&mut self, threads: Vec<ThreadSummary>) {
        self.product.catalog_clock += 1;
        for thread in &threads {
            self.product
                .catalog_changes
                .insert(thread.id.clone(), self.product.catalog_clock);
        }
        self.merge_summaries(threads);
    }
    pub(crate) fn merge_summaries(&mut self, threads: Vec<ThreadSummary>) {
        if let Some(core) = self.core.upgrade() {
            let logical = &mut self.product.logical;
            let ids = threads
                .iter()
                .filter(|t| {
                    t.parent.is_none()
                        && !logical.by_id.contains_key(&t.id)
                        && core.may_be_managed(&t.id)
                        && logical.requested.insert(t.id.clone())
                })
                .map(|t| t.id.clone())
                .collect();
            self.request_bindings(ids);
        }
        for thread in threads {
            if thread.archived || thread.parent.is_some() {
                self.clear_unread(&thread.id);
            }
            self.product.notices.observe(&thread, &self.product.prefs);
            if thread.id == self.selected {
                self.product.raw.dirty |= self
                    .product
                    .thread
                    .as_ref()
                    .is_none_or(|before| before.status != thread.status);
                self.product.thread = Some(thread.clone());
            }
            if let Some(&at) = self.product.catalog_ids.get(&thread.id) {
                self.catalog[at] = thread;
            } else {
                self.product
                    .catalog_ids
                    .insert(thread.id.clone(), self.catalog.len());
                self.catalog.push(thread);
            }
        }
        self.product.sidebar_dirty = true;
    }
    pub(crate) fn remove_threads(&mut self, ids: Vec<String>) {
        self.product.catalog_clock += 1;
        for id in &ids {
            self.recent.remove(id);
            self.clear_unread(id);
            self.product.notices.remove(id);
            self.product
                .catalog_changes
                .insert(id.clone(), self.product.catalog_clock);
            self.product
                .pages
                .remove(&crate::catalogue::Scope::Children(id.clone()));
        }
        let removed: HashSet<_> = ids.into_iter().collect();
        if removed.contains(&self.child.id)
            || self
                .child
                .list
                .as_ref()
                .is_some_and(|id| removed.contains(id))
        {
            self.close_child();
        }
        self.catalog.retain(|thread| !removed.contains(&thread.id));
        self.product.catalog_ids = self
            .catalog
            .iter()
            .enumerate()
            .map(|(at, thread)| (thread.id.clone(), at))
            .collect();
        if removed.contains(&self.selected) {
            self.snapshot_ready = false;
            self.new_thread(None);
            self.product.new_thread_open = false;
        }
        self.product.sidebar_dirty = true;
        self.sync_subscriptions();
    }
    pub(crate) fn new_thread(&mut self, cwd: Option<String>) {
        self.restoring_thread = false;
        self.retain_current_session();
        self.cancel_main_history();
        self.close_child();
        self.workspace.open = false;
        #[cfg(windows)]
        self.cancel_voice();
        self.generation += 1;
        self.product.raw.clear();
        self.product.new_thread_open = true;
        self.product.focus_composer = true;
        self.selected.clear();
        self.clear_session_snapshot();
        self.product.thread = None;
        self.product.replace_options(Vec::new());
        self.product.commands.clear();
        self.product.queue.clear();
        self.product.usage = Default::default();
        self.product.new_options = Default::default();
        self.opening = false;
        self.open_error = None;
        if self.product.connected {
            self.status.clear();
        }
        self.product.settings_page = None;
        self.sync_subscriptions();
        if let Some(cwd) = cwd {
            if crate::sidebar::path_key(&cwd) != crate::sidebar::path_key(&self.product.cwd) {
                self.product.new_worktree.project_changed();
            }
            self.product.cwd = cwd;
        }
        // Branches and worktrees may have changed outside since the project was last asked.
        let cwd = self.product.cwd.clone();
        if !cwd.is_empty() {
            self.request_worktrees(&cwd);
        }
        self.load_options(false);
    }
    pub(crate) fn load_options(&mut self, prepare: bool) {
        let agent = self
            .product
            .thread
            .as_ref()
            .map(|t| t.agent_id.clone())
            .unwrap_or_else(|| self.product.agent.clone());
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_else(|| self.product.cwd.clone());
        if !agent.is_empty() {
            if self.selected.is_empty() {
                let option_error = self.product.new_options.failure().map(str::to_owned);
                let version = self
                    .product
                    .agents
                    .iter()
                    .find(|entry| entry.id == agent)
                    .and_then(|entry| entry.version.as_deref());
                let changed = self.product.new_options.begin(
                    &agent,
                    &cwd,
                    version,
                    self.product.prefs["bypassMemoryScope"] == "global",
                );
                if changed {
                    self.product.replace_options(Vec::new());
                }
                if prepare {
                    self.product.new_options.prepare();
                }
                if (changed || prepare)
                    && (option_error.as_ref() == Some(&self.status)
                        || self.status
                            == assets::text(&self.product.prefs, "composer.modelUnavailable"))
                {
                    self.status.clear();
                }
            }
            let selected = if self.selected.is_empty() {
                self.product
                    .new_options
                    .model_request(&self.product.options)
            } else {
                BTreeMap::new()
            };
            self.fetch(
                "agents.options",
                json!({"agentId":agent,"cwd":cwd,"selected":selected,"prepare":prepare}),
                "options",
            );
        }
    }
    pub(crate) fn send_draft(&mut self) {
        self.send_draft_mode(None);
    }
    pub(crate) fn send_draft_mode(&mut self, mode: Option<String>) {
        self.send_draft_in(mode, None);
    }
    /// Sends the draft; a new conversation starts in `cwd` when given, which is how a worktree
    /// made for it receives the first message.
    pub(crate) fn send_draft_in(&mut self, mode: Option<String>, mut cwd: Option<String>) {
        let thread = self.selected.clone();
        if self.unresolved_model() {
            self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                "请选择模型，或按原文保留 @ 内容"
            } else {
                "Choose a model or keep the @ text literally"
            }
            .into();
            return;
        }
        if !self.product.connected
            || self.product.new_worktree.creating
            || self.opening
            || self.drafts_send_blocked(&thread)
            || self.product.pending.values().any(|pending| {
                matches!(pending,
                Pending::Attachment { thread: owner, .. } if owner == &thread)
            })
        {
            return;
        }
        if thread.is_empty() && (self.product.new_options.loading() || !self.new_agent_can_send()) {
            return;
        }
        let text = self.drafts.get(&thread).cloned().unwrap_or_default();
        let attachments = self
            .product
            .attachments
            .get(&thread)
            .cloned()
            .unwrap_or_default();
        if self.product.pending_sends.contains(&thread)
            || self
                .product
                .pending
                .values()
                .any(|p| matches!(p,Pending::RoutePreview(id,_) if id==&thread))
            || self.product.recovery.contains_key(&thread)
            || (text.trim().is_empty()
                && attachments.is_empty()
                && self.product.reviews.get(&thread).is_none_or(Vec::is_empty)
                && self.product.replies.get(&thread).is_none_or(Vec::is_empty))
        {
            return;
        }
        // Images attached for another agent stay in the draft rather than reach one that
        // declares no image input.
        if attachments
            .iter()
            .any(|part| matches!(part, ContentBlock::Image { .. }))
            && self
                .attachment_agent()
                .is_none_or(|agent| !agent.capabilities.image_input)
        {
            self.status = self.no_images();
            return;
        }
        #[cfg(windows)]
        self.cancel_voice();
        let reviews = self
            .product
            .reviews
            .get(&thread)
            .cloned()
            .unwrap_or_default();
        let replies = self
            .product
            .replies
            .get(&thread)
            .cloned()
            .unwrap_or_default();
        let mut parts: Vec<_> = replies.iter().map(crate::replies::Reply::message).collect();
        if !text.trim().is_empty() {
            parts.push(text.clone());
        }
        parts.extend(reviews.iter().map(crate::review::Draft::message));
        let message = parts.join("\n\n");
        if self.product.routes.contains_key(&thread)
            && message.split_whitespace().next() == Some("/btw")
        {
            self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                "请先取消模型切换，再向当前模型发起侧问。"
            } else {
                "Remove the selected destination before asking the current model a side question."
            }
            .into();
            return;
        }
        if self.side_command(&message, &attachments) {
            return;
        }
        if thread.is_empty() && cwd.is_none() && self.wants_new_worktree() {
            match self.new_worktree_path() {
                Some(path) => cwd = Some(path),
                None => return,
            }
        }
        let mut content = attachments.clone();
        if !parts.is_empty() {
            content.insert(0, ContentBlock::Text { text: message });
        }
        if let Some(paths) = self.product.mentioned.get(&thread) {
            for path in paths {
                if text.contains(&format!("@{path}")) {
                    content.push(ContentBlock::File {
                        path: path.clone(),
                        name: path.rsplit(['/', '\\']).next().map(str::to_owned),
                    });
                }
            }
        }
        if let Some(original) = self.product.recovered_blocks.get(&thread)
            && replies.is_empty()
            && reviews.is_empty()
        {
            let original_text = original
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>();
            if original_text == text
                && original
                    .iter()
                    .filter(|b| !matches!(b, ContentBlock::Text { .. }))
                    .eq(attachments.iter())
            {
                content.clone_from(original);
            }
        }
        let mode = mode
            .as_deref()
            .filter(|mode| matches!(*mode, "queue" | "steer"))
            .unwrap_or_else(|| self.default_send_mode());
        let mode = if self.can_steer() { mode } else { "queue" };
        let receipt = uuid::Uuid::new_v4().to_string();
        let mut managed = None;
        if thread.is_empty()
            && let Some(selection) = self.product.routes.get(&thread)
        {
            let target = &selection.target;
            if self.product.agent != target.agent_id
                || !self.product.options.iter().any(|o| {
                    o.id == target.option_id
                        && o.category == arco_proto::ConfigCategory::Model
                        && o.current_value == target.model
                        && o.choices
                            .iter()
                            .any(|c| c.value == target.model && !c.danger)
                })
            {
                self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                    "所选模型暂不可用，请重新选择"
                } else {
                    "Selected model is unavailable. Refresh the model list."
                }
                .into();
                return;
            }
        } else if let Some(selection) = self.product.routes.get_mut(&thread) {
            let approved = std::mem::take(&mut selection.approved);
            // Switching the destination must never rewrite an owner's budget policy.
            let mut intent = json!({"threadId":thread,"target":selection.target,"content":content});
            if selection.history_pages > 0 {
                intent["historyPages"] = json!(selection.history_pages);
            }
            if let Some((previous, preview)) = &selection.preview
                && approved
                && previous == &intent
            {
                intent["approval"] = json!(preview.digest);
                intent["allowAccessChange"] = json!(selection.allow_access);
                intent["allowTransfer"] = json!(selection.allow_transfer);
                intent["approvedSources"] = json!(selection.approved_sources);
                intent["handoff"] = json!(preview.text);
                intent["clientMessageId"] = json!(receipt);
                managed = Some(intent);
            } else {
                selection.preview = None;
                let pending = Pending::RoutePreview(thread, intent.clone());
                intent["clientMessageId"] = json!(receipt);
                self.rpc("conversations.preview", intent, pending);
                return;
            }
        }
        self.product.review_receipts.insert(
            receipt.clone(),
            (text.clone(), reviews.clone(), replies.clone()),
        );
        let (method, params) = if let Some(intent) = managed {
            ("conversations.submit", intent)
        } else if thread.is_empty() {
            (
                "threads.start",
                json!({"agentId":self.product.agent,"cwd":cwd.as_deref().unwrap_or(&self.product.cwd),"content":content,"options":self.product.new_options.submitted(&self.product.options),"clientMessageId":receipt}),
            )
        } else {
            (
                "threads.send",
                json!({"threadId":thread,"content":content,"mode":mode,"clientMessageId":receipt}),
            )
        };
        let draft_owner = thread.clone();
        self.product.pending_sends.insert(thread.clone());
        self.rpc(
            method,
            params.clone(),
            Pending::Sent {
                thread,
                text,
                attachments,
                reviews,
                replies,
                method,
                params,
                generation: self.generation,
            },
        );
        self.mark_draft(&draft_owner);
    }
    fn restore_held_body(&mut self, id: &str, blocks: Vec<ContentBlock>, context: Option<String>) {
        self.product.recovered_context.remove(id);
        if let Some(verified) = context {
            self.product.recovered_context.insert(id.into(), verified);
        }
        let text = blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        self.drafts.insert(id.into(), text);
        let files = self.product.attachments.entry(id.to_owned()).or_default();
        files.extend(
            blocks
                .iter()
                .filter(|b| !matches!(b, ContentBlock::Text { .. }))
                .cloned(),
        );
        self.product.recovered_blocks.insert(id.into(), blocks);
        self.mark_draft(id);
    }

    pub(crate) fn restore_draft(&mut self, thread: &str, content: Vec<ContentBlock>) {
        let draft = self.drafts.entry(thread.into()).or_default();
        for part in content {
            if let ContentBlock::Text { text } = part {
                if !draft.is_empty() {
                    draft.push('\n');
                }
                draft.push_str(&text);
            } else {
                self.product
                    .attachments
                    .entry(thread.into())
                    .or_default()
                    .push(part);
            }
        }
        self.mark_draft(thread);
    }
    fn recover_send(&mut self, thread: String, method: &'static str, mut params: Value) -> bool {
        let content = match serde_json::from_value::<Vec<ContentBlock>>(params["content"].clone()) {
            Ok(content) => content,
            Err(error) => {
                self.status = error.to_string();
                return false;
            }
        };
        let text = content
            .iter()
            .filter_map(|part| {
                if let ContentBlock::Text { text } = part {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let attachments = content
            .into_iter()
            .filter(|part| !matches!(part, ContentBlock::Text { .. }))
            .collect();
        let (text, reviews, replies) = params["clientMessageId"]
            .as_str()
            .and_then(|id| self.product.review_receipts.get(id))
            .cloned()
            .unwrap_or((text, Vec::new(), Vec::new()));
        params["recoverOnly"] = json!(true);
        self.product.pending_sends.insert(thread.clone());
        self.rpc(
            method,
            params.clone(),
            Pending::Sent {
                thread: thread.clone(),
                text,
                attachments,
                reviews,
                replies,
                method,
                params,
                generation: self.generation,
            },
        );
        self.product.recovery.remove(&thread);
        self.mark_draft(&thread);
        true
    }
    pub(crate) fn cancel_find_reveal(&mut self) {
        if self.search_jump.take().is_some() {
            self.supersede_fetch("search-item");
        }
        if self.find_reveal.take().is_some() {
            self.restore = None;
        }
    }
    pub(crate) fn close_find(&mut self) {
        self.product.find_open = false;
        self.cancel_find_reveal();
        *self.product.revisions.entry("find").or_default() += 1;
    }
    pub(crate) fn submit_find(&mut self) {
        self.cancel_find_reveal();
        self.product.find_results = Value::Null;
        self.product.find_at = 0;
        self.product.find_total = 0;
        self.fetch(
            "threads.find",
            json!({"threadId":self.selected,"query":self.product.find}),
            "find",
        );
    }
    /// Drops the results of an older query and any reply still on its way.
    pub(crate) fn forget_find(&mut self) {
        self.cancel_find_reveal();
        self.product.find_results = Value::Null;
        self.product.find_at = 0;
        self.product.find_total = 0;
        *self.product.revisions.entry("find").or_default() += 1;
    }
    pub(crate) fn step_find(&mut self, forward: bool) {
        let count = self.product.find_total;
        if count == 0 {
            return;
        }
        self.product.find_at = if forward {
            (self.product.find_at + 1) % count
        } else {
            (self.product.find_at + count - 1) % count
        };
        self.find_target();
    }
    pub(crate) fn find_target(&mut self) {
        let mut occurrence = self.product.find_at;
        let mut ordinal = None;
        for found in self.product.find_results["matches"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
        {
            let count = find_count(found);
            if occurrence < count {
                ordinal = found["ordinal"].as_u64();
                break;
            }
            occurrence -= count;
        }
        self.cancel_find_reveal();
        if let Some(ordinal) = ordinal {
            let part = self
                .timeline
                .find_part(ordinal, &self.product.find, occurrence);
            self.find_reveal = Some(ordinal);
            self.restore = Some((ordinal, part, 0.));
            self.pinned = None;
        }
    }
    pub(crate) fn dialogs(&mut self, ui: &mut Ui<'_>) {
        self.history_dialog(ui);
        self.reply_dialog(ui);
        if self.product.auth.is_some() && !self.product.auth_shown {
            ui.open_dialog("agent-auth");
            self.product.auth_shown = true;
        } else if self.product.auth_shown && !ui.is_dialog_open("agent-auth") {
            self.product.auth = None;
            self.product.auth_agent = None;
            self.product.auth_request = None;
            self.product.auth_shown = false;
        }
        if let Some(auth) = self.product.auth.clone() {
            ui.dialog("agent-auth")
                .title(assets::t("native.signInTitle"))
                .w(crate::settings::DIALOG_WIDTH)
                .children(|ui| {
                    if let Some(message) = &auth.message {
                        ui.text(message).muted().w_fill().selectable();
                    }
                    if let Some(code) = &auth.code {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(code)
                                .mono()
                                .text_size(24.)
                                .font_semibold()
                                .w_fill()
                                .selectable();
                            if ui
                                .button(crate::assets::t("common.copy"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                ui.copy_text(code);
                            }
                        });
                    }
                    let (close, check, open) = crate::settings::dialog_footer(ui, |ui| {
                        let close = ui
                            .button(crate::assets::t("common.close"))
                            .ghost()
                            .clicked();
                        let check = ui
                            .button(crate::assets::t("signin.check"))
                            .when(auth.url.is_some(), |button| button.outline())
                            .when(auth.url.is_none(), |button| button.primary())
                            .clicked();
                        let open = auth.url.is_some()
                            && ui
                                .button(crate::assets::t("open.browser"))
                                .primary()
                                .clicked();
                        (close, check, open)
                    });
                    if let Some(url) = auth.url.as_ref().filter(|_| open) {
                        self.open_link(url);
                    }
                    if check {
                        self.fetch("agents.refresh", json!({}), "agents");
                    }
                    if close {
                        self.product.auth = None;
                        self.product.auth_agent = None;
                        self.product.auth_request = None;
                        self.product.auth_shown = false;
                        ui.close_dialog("agent-auth");
                    }
                });
        }
        if self.product.confirm != self.product.confirm_shown {
            self.product.confirm_shown = self.product.confirm.clone();
            if self.product.confirm.is_some() {
                ui.open_dialog("confirm-action");
            }
        } else if self.product.confirm.is_some() && !ui.is_dialog_open("confirm-action") {
            self.cancel_confirmation();
        }
        if let Some((method, params, label)) = self.product.confirm.clone() {
            let prefs = self.product.prefs.clone();
            let dialog = ui
                .dialog("confirm-action")
                .title(&label)
                .w(crate::settings::DIALOG_WIDTH);
            dialog.children(|ui| {
                let quit = method == "quit" && params["work"].is_array();
                let zh = assets::language(&prefs).starts_with("zh");
                if quit {
                    crate::quit::details(ui, &params, zh);
                }
                let (cancel, confirm) = crate::settings::dialog_footer(ui, |ui| {
                    let cancel = ui
                        .button(assets::text(&prefs, "common.cancel"))
                        .ghost()
                        .clicked();
                    let confirm = ui
                        .button(if quit {
                            if zh { "仍要退出" } else { "Quit anyway" }.to_owned()
                        } else {
                            assets::text(&prefs, "common.confirm")
                        })
                        .danger()
                        .clicked();
                    (cancel, confirm)
                });
                if cancel {
                    self.cancel_confirmation();
                    ui.close_dialog("confirm-action");
                }
                if confirm {
                    self.product.confirm = None;
                    self.product.confirm_shown = None;
                    match method {
                        "quit" => {
                            self.request_shutdown();
                            ui.waker().wake();
                        }
                        #[cfg(windows)]
                        "native-update" => {
                            // If work started while the dialog was open, show the stop-work warning first.
                            if params["active"] == true || !self.native_has_work() {
                                self.prepare_native_update();
                            } else {
                                ui.waker().wake();
                            }
                        }
                        _ => self.action(method, params),
                    }
                    ui.close_dialog("confirm-action");
                }
            });
        }
        let recovery = self
            .product
            .recovery
            .get(&self.selected)
            .map(|value| (self.selected.clone(), value.clone()))
            .or_else(|| {
                self.product
                    .recovery
                    .iter()
                    .next()
                    .map(|(id, value)| (id.clone(), value.clone()))
            });
        if let Some((thread, (method, params))) = recovery {
            ui.open_dialog("recover-send");
            ui.dialog("recover-send")
                .title(assets::t("native.deliveryUnknownTitle"))
                .w(crate::settings::DIALOG_WIDTH)
                .children(|ui| {
                    ui.text(assets::t("native.deliveryUnknownBody"))
                        .muted()
                        .w_fill();
                    let connected = self.product.connected;
                    let (history, check) = crate::settings::dialog_footer(ui, |ui| {
                        let history = ui
                            .button(assets::t("native.deliveryHistory"))
                            .ghost()
                            .clicked();
                        let check = ui
                            .button(assets::t("native.deliveryCheck"))
                            .primary()
                            .disabled(!connected)
                            .clicked();
                        (history, check)
                    });
                    if check && self.recover_send(thread.clone(), method, params) {
                        ui.close_dialog("recover-send");
                    }
                    if history {
                        if let Some((_, old)) = self.product.recovery.remove(&thread)
                            && let Some(id) = old["clientMessageId"].as_str()
                        {
                            self.product.review_receipts.remove(id);
                        }
                        self.mark_draft(&thread);
                        ui.close_dialog("recover-send");
                        if !thread.is_empty() {
                            self.open(thread);
                        } else {
                            ui.open_dialog("search");
                        }
                    }
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_receipts_and_failures_stay_with_their_thread() {
        let mut app = Conversation::default();
        app.selected = "a".into();
        app.fetch("threads.raw", json!({"threadId":"a","limit":2000}), "raw");
        let old = app.product.next;
        app.open("b".into());
        app.receive_reply(
            old,
            json!({"entries":[{"ts":1,"direction":"stderr","text":"old"}]}),
        );
        assert!(app.product.raw.entries.is_empty());
        app.fetch("threads.raw", json!({"threadId":"b","limit":2000}), "raw");
        app.product.raw.loading = true;
        app.receive_reply(app.product.next, json!({"entries":[{"ts":42,"direction":"sent","text":"current"}],"cursor":"next","prefixLen":0,"retained":2000}));
        assert!(!app.product.raw.loading);
        assert_eq!(app.product.raw.entries[0].entry.ts, 42);
        assert_eq!(
            app.product.raw.entries[0].entry.direction,
            arco_proto::RawDirection::Sent
        );
        assert_eq!(app.product.raw.cursor.as_deref(), Some("next"));
        app.fetch("threads.raw", json!({"threadId":"b","limit":2000}), "raw");
        let old = app.product.next;
        app.new_thread(None);
        app.reject_reply(old, "fixture".into(), "old failure".into());
        assert!(app.product.raw.entries.is_empty() && app.product.raw.cursor.is_none());
        assert!(app.product.raw.dirty);
        assert_ne!(app.status, "old failure");
    }
    #[test]
    fn a_send_receipt_removes_only_the_attachments_it_carried() {
        let image = |data: &str| ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(data.into()),
            uri: None,
        };
        let mut app = Conversation::default();
        app.selected = "a".into();
        app.product
            .attachments
            .insert("a".into(), vec![image("A"), image("A"), image("B")]);
        app.product.pending_sends.insert("a".into());
        app.rpc(
            "threads.send",
            json!({"threadId":"a"}),
            Pending::Sent {
                thread: "a".into(),
                text: String::new(),
                attachments: vec![image("A")],
                reviews: vec![],
                replies: vec![],
                method: "threads.send",
                params: json!({"threadId":"a"}),
                generation: app.generation,
            },
        );
        app.receive_reply(app.product.next, json!({}));
        assert_eq!(app.product.attachments["a"], vec![image("A"), image("B")]);
        assert!(!app.product.pending_sends.contains("a"));
    }
    #[test]
    fn resolved_questions_clear_only_the_matching_thread_and_item_on_every_ingress() {
        for ingress in 0..3 {
            let mut app = Conversation::default();
            app.selected = "a".into();
            for (thread, item) in [("a", "turn1:n:1"), ("a", "turn2:n:1"), ("b", "turn1:n:1")] {
                app.product.question_drafts.insert(
                    (thread.into(), item.into()),
                    AnswerDraft {
                        selected: BTreeMap::from([("choice".into(), vec![thread.into()])]),
                        free: HashMap::from([("choice".into(), item.into())]),
                    },
                );
            }
            let item = arco_proto::Item {
                id: "turn1:n:1".into(),
                ordinal: 1,
                ts: None,
                turn_id: Some("turn1".into()),
                kind: arco_proto::ItemKind::Request(arco_proto::InteractionRequest {
                    request_id: "n:1".into(),
                    call_id: None,
                    title: "Choose".into(),
                    detail: None,
                    body: arco_proto::RequestBody::Questions { questions: vec![] },
                    resolution: Some(arco_proto::RequestResolution::Cancelled),
                }),
            };
            match ingress {
                0 => app.event(1, arco_proto::ThreadEvent::ItemUpdated { item }),
                1 => app.update_model(crate::backend::Update::Earlier(
                    app.generation,
                    arco_proto::rpc::ThreadItemsResult {
                        items: vec![item],
                        has_more: false,
                    },
                )),
                _ => {
                    let thread = serde_json::from_value(json!({"id":"a","nativeId":"a","agentId":"codex","title":"a","cwd":"C:/work","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
                    app.update_model(crate::backend::Update::opened(
                        app.generation,
                        arco_proto::rpc::ThreadOpenResult {
                            thread,
                            items: vec![item],
                            has_more: false,
                            seq: 1,
                            options: vec![],
                            commands: vec![],
                            usage: ThreadUsage::default(),
                            queue: vec![],
                        },
                    ));
                }
            }
            app.finish_history_for_test();
            assert!(
                !app.product
                    .question_drafts
                    .contains_key(&("a".into(), "turn1:n:1".into()))
            );
            assert_eq!(
                app.product.question_drafts[&("a".into(), "turn2:n:1".into())].selected["choice"],
                ["a"]
            );
            assert_eq!(
                app.product.question_drafts[&("b".into(), "turn1:n:1".into())].free["choice"],
                "turn1:n:1"
            );
            assert!(
                !app.product
                    .question_drafts
                    .contains_key(&("a".into(), "turn3:n:1".into()))
            );
        }
    }
    fn agent(id: &str) -> AgentInfo {
        serde_json::from_value(json!({"id":id,"name":id,"kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap()
    }
    #[test]
    fn new_targets_restore_after_either_startup_reply_order() {
        for agents_first in [true, false] {
            let mut app = Conversation::default();
            app.fetch("prefs.get", json!({}), "prefs");
            let prefs_id = app.product.next;
            app.fetch("agents.list", json!({}), "agents");
            let agents_id = app.product.next;
            let prefs = json!({"prefs":{"lastAgent":"b","lastProject":"C:/work"}});
            let agents = json!({"agents":[agent("a"),agent("b")]});
            if agents_first {
                app.receive_reply(agents_id, agents);
                app.receive_reply(prefs_id, prefs);
            } else {
                app.receive_reply(prefs_id, prefs);
                app.receive_reply(agents_id, agents);
            }
            assert_eq!(app.product.agent, "b");
            assert_eq!(app.product.cwd, "C:/work");
            assert!(
                app.product
                    .new_options
                    .target_matches("b", "C:/work", None, false)
            );
        }
    }
    #[test]
    fn default_selection_skips_an_installed_agent_with_a_detection_error() {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.prefs = json!({"lastAgent":"broken"});
        let mut broken = agent("broken");
        broken.error = Some("Unsupported binary".into());
        app.product.agents = vec![broken, agent("working")];
        app.restore_new_target();
        assert_eq!(app.product.agent, "working");
        assert_eq!(app.product.usable_agents().count(), 1);
    }
    #[test]
    fn initial_option_errors_and_timeouts_block_sends_until_retried_or_defaults_are_chosen() {
        for code in ["invalid_params", "not_installed", "delivery_unknown"] {
            let mut app = Conversation::default();
            app.product.ready = true;
            app.product.connected = true;
            app.product.new_thread_open = true;
            app.product.agent = "agent".into();
            app.product.agents = vec![agent("agent")];
            app.product.cwd = "C:/missing".into();
            app.drafts.insert(String::new(), "verbatim text".into());
            app.load_options(false);
            let request = app.product.next;
            app.reject_reply(request, code.into(), "Could not load options".into());
            assert_eq!(
                app.product.new_options.failure(),
                Some("Could not load options")
            );
            assert!(!app.product.new_options.unavailable());
            assert!(!app.composer_enabled());
            app.send_draft();
            assert!(app.product.pending_sends.is_empty());
            assert_eq!(app.drafts[""], "verbatim text");
            app.load_options(true);
            assert!(app.product.new_options.fetching());
            assert!(app.product.new_options.failure().is_none());
            let retry = app.product.next;
            app.receive_reply(
                retry,
                json!({"options":[],"commands":[],"needsSession":false}),
            );
            assert!(app.composer_enabled());
            assert!(
                app.product
                    .new_options
                    .submitted(&app.product.options)
                    .is_empty()
            );
        }
    }
    #[test]
    fn malformed_initial_options_can_use_explicit_defaults_but_never_bypass_agent_availability() {
        for unavailable in 0..4 {
            let mut app = Conversation::default();
            app.product.ready = true;
            app.product.connected = true;
            app.product.new_thread_open = true;
            app.product.agent = "agent".into();
            let mut available = agent("agent");
            match unavailable {
                1 => available.installed = false,
                2 => available.error = Some("Unsupported binary".into()),
                3 => available.auth.state = arco_proto::AuthState::Required,
                _ => {}
            }
            app.product.agents = vec![available];
            app.drafts.insert(String::new(), "verbatim text".into());
            app.load_options(false);
            let request = app.product.next;
            app.receive_reply(request, json!({"options":"invalid","commands":[]}));
            assert!(app.product.new_options.failure().is_some());
            assert!(!app.composer_enabled());
            app.product.new_options.use_default();
            app.send_draft();
            assert_eq!(app.product.pending_sends.contains(""), unavailable == 0);
            if unavailable == 0 {
                assert!(
                    matches!(&app.product.pending[&app.product.next],Pending::Sent{params,..} if params["options"]==json!({})&&params["content"]==json!([{"type":"text","text":"verbatim text"}]))
                );
            } else {
                assert!(app.product.pending.is_empty());
            }
        }
    }
    #[test]
    fn choosing_a_font_preset_clears_the_previous_numeric_override() {
        let mut app = Conversation::default();
        app.product.prefs = json!({"chatFontSize":15.5});
        app.pref("fontScale", json!("xlarge"));
        assert!(app.product.prefs["chatFontSize"].is_null());
        assert_eq!(assets::chat_size(&app.product.prefs), 17.);
    }
    #[test]
    fn an_unconfirmed_model_reply_cannot_send_a_different_model_implicitly() {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.agent = "agent".into();
        app.product.agents = vec![agent("agent")];
        app.product.prefs = json!({"agentOptions":{"agent":{"model":"b"}}});
        app.product.options=serde_json::from_value(json!([{"id":"model","name":"Model","category":"model","currentValue":"a","choices":[{"value":"a","name":"A","danger":false},{"value":"b","name":"B","danger":false}]}])).unwrap();
        app.product.new_options.begin("agent", "", None, false);
        app.product.new_options.accept(
            &app.product.prefs,
            "agent",
            "",
            &mut app.product.options,
            false,
        );
        app.fetch("agents.options", json!({}), "options");
        let id = app.product.next;
        app.receive_reply(id, json!({"options":[],"commands":[],"needsSession":true}));
        app.drafts.insert(String::new(), "verbatim text".into());
        app.send_draft();
        assert!(app.product.pending.is_empty());
        assert!(app.product.new_options.unavailable());
        app.product.new_options.use_default();
        app.send_draft();
        assert!(
            matches!(&app.product.pending[&app.product.next],Pending::Sent{params,..} if params["options"]==json!({})&&params["content"]==json!([{"type":"text","text":"verbatim text"}]))
        );
    }
    fn pending(thread: &str) -> Pending {
        Pending::Sent {
            thread: thread.into(),
            text: format!("draft {thread}"),
            attachments: Vec::new(),
            reviews: Vec::new(),
            replies: Vec::new(),
            method: "threads.send",
            params: json!({"threadId":thread,"clientMessageId":format!("receipt-{thread}")}),
            generation: 0,
        }
    }
    #[test]
    fn recovered_handoff_is_never_part_of_the_plain_draft() {
        let mut app = Conversation::default();
        let context = format!(
            "{}[\"provider\",\"assistant\",\"previous\"]\n\n",
            arco_proto::conversation::HANDOFF_HEADER
        );
        app.restore_held_body(
            "thread",
            vec![ContentBlock::Text {
                text: " exact ".into(),
            }],
            Some(context.clone()),
        );
        assert_eq!(app.drafts["thread"], " exact ");
        assert_eq!(app.product.recovered_context["thread"], context);
    }

    #[test]
    fn held_draft_retains_interleaved_blocks_and_exact_whitespace() {
        let mut app = Conversation::default();
        app.selected = "thread".into();
        app.product.connected = true;
        let body = vec![
            ContentBlock::Text {
                text: "  first\r\n".into(),
            },
            ContentBlock::File {
                path: "x".into(),
                name: None,
            },
            ContentBlock::Text {
                text: "second  ".into(),
            },
        ];
        app.restore_held_body("thread", body.clone(), None);
        app.send_draft();
        let Pending::Sent { params, .. } = &app.product.pending[&app.product.next] else {
            panic!("missing send")
        };
        assert_eq!(params["content"], json!(body));
    }

    #[test]
    fn stale_takeover_requests_a_preview_without_reusing_consent() {
        let mut app = Conversation::default();
        let mut request = pending("chat");
        if let Pending::Sent { method, params, .. } = &mut request {
            *method = "conversations.submit";
            *params = json!({
                "threadId":"chat", "clientMessageId":"old", "approval":"expired",
                "allowAccessChange":true, "allowTransfer":true, "handoff":"old text",
                "content":[{"type":"text","text":"  draft  "}]
            });
        }
        app.product.pending.insert(7, request);
        app.product.pending_sends.insert("chat".into());
        app.reject_reply(
            7,
            "busy".into(),
            "Review refreshed context before sending".into(),
        );
        assert!(!app.product.pending_sends.contains("chat"));
        let Pending::RoutePreview(thread, body) = &app.product.pending[&app.product.next] else {
            panic!("expected a fresh preview");
        };
        assert_eq!(thread, "chat");
        assert_eq!(
            body,
            &json!({"threadId":"chat","content":[{"type":"text","text":"  draft  "}]})
        );
    }
    #[test]
    fn a_background_acknowledgement_keeps_the_current_send_locked() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.selected = "b".into();
        for (id, thread) in [(1, "a"), (2, "b")] {
            app.product.pending.insert(id, pending(thread));
            app.product.pending_sends.insert(thread.into());
            app.drafts.insert(thread.into(), format!("draft {thread}"));
        }
        app.receive_reply(1, json!({}));
        assert!(app.product.pending_sends.contains("b"));
        assert_eq!(app.drafts.get("b").unwrap(), "draft b");
        let count = app.product.pending.len();
        app.send_draft();
        assert_eq!(app.product.pending.len(), count);
    }
    #[test]
    fn takeover_receipts_preserve_ambiguous_and_rejected_drafts() {
        for phase in [
            "unknown",
            "dispatching",
            "held",
            "queued",
            "cancelled",
            "rejected",
            "superseded",
            "possible",
            "confirmed",
            "settled",
            "missing",
            "wrong",
        ] {
            let mut app = Conversation::default();
            let mut request = pending("chat");
            if let Pending::Sent { method, .. } = &mut request {
                *method = "conversations.submit";
            }
            app.product.pending.insert(7, request);
            app.product.pending_sends.insert("chat".into());
            app.drafts.insert("chat".into(), "draft chat".into());
            let receipt = if phase == "wrong" {
                "other"
            } else {
                "receipt-chat"
            };
            let mut value = json!({"thread":{"id":"claude:t","agentId":"claude","nativeId":"t","title":"Test","updatedAt":1,"source":"cli","status":"idle","live":true,"resumable":true,"childCount":0,"archived":false},
                "op":{"operationId":receipt,"conversationId":"chat","revision":1,"phase":if phase=="wrong"{"confirmed"}else{phase},"reasons":[]}});
            if phase == "missing" {
                value.as_object_mut().unwrap().remove("op");
            }
            app.receive_reply(7, value);
            let accepted = matches!(phase, "possible" | "confirmed" | "settled");
            assert_eq!(app.drafts.contains_key("chat"), !accepted, "{phase}");
            assert_eq!(
                app.product.recovery.contains_key("chat"),
                !accepted && !matches!(phase, "cancelled" | "rejected"),
                "{phase}"
            );
        }
    }

    #[test]
    fn invalid_send_results_retain_the_draft_and_original_delivery_receipt() {
        for (method, value) in [
            ("threads.send", Value::Null),
            ("threads.send", json!([])),
            ("threads.start", json!({})),
        ] {
            let mut app = Conversation::default();
            let mut request = pending("chat");
            if let Pending::Sent {
                method: current, ..
            } = &mut request
            {
                *current = method;
            }
            app.product.pending.insert(7, request);
            app.product.pending_sends.insert("chat".into());
            app.drafts.insert("chat".into(), "draft chat".into());
            app.receive_reply(7, value);
            assert_eq!(app.drafts["chat"], "draft chat");
            assert_eq!(
                app.product.recovery["chat"].1["clientMessageId"],
                "receipt-chat"
            );
            assert!(!app.product.pending_sends.contains("chat"));
        }
    }
    #[test]
    fn attachment_fallback_is_visible_and_stays_with_the_picker_owner() {
        for result in [
            Value::Null,
            json!({"path":"spec.txt","resolvedPath":"C:/spec.txt","sizeBytes":1,"content":{"kind":"text","text":"x","truncated":false}}),
            json!({"path":"spec.txt","resolvedPath":"C:/spec.txt","sizeBytes":1,"content":{"kind":"image","mimeType":"image/png","base64":"opaque"}}),
        ] {
            let mut app = Conversation::default();
            app.selected = "elsewhere".into();
            app.drafts.insert("chat".into(), "review this".into());
            app.product.pending.insert(
                1,
                Pending::Attachment {
                    thread: "chat".into(),
                    path: "spec.txt".into(),
                    inline_images: false,
                },
            );
            app.receive_reply(1, result);
            assert_eq!(app.drafts["chat"], "review this @spec.txt ");
            assert!(app.product.mentioned["chat"].contains("spec.txt"));
            assert!(!app.drafts.contains_key("elsewhere"));
            assert!(
                app.product
                    .attachments
                    .get("chat")
                    .is_none_or(Vec::is_empty)
            );
        }
    }
    #[test]
    fn a_core_failure_retains_each_unconfirmed_receipt_without_resending() {
        let mut app = Conversation::default();
        app.selected = "a".into();
        app.drafts.insert("a".into(), "draft a".into());
        for (id, thread) in [(1, "a"), (2, "b")] {
            app.product.pending.insert(id, pending(thread));
            app.product.pending_sends.insert(thread.into());
        }
        app.update_model(crate::backend::Update::Stopped("disconnected".into()));
        assert_eq!(app.product.recovery.len(), 2);
        assert!(app.product.pending_sends.is_empty());
        app.product.connected = true;
        app.send_draft();
        assert!(app.product.pending.is_empty());
        assert_eq!(app.drafts["a"], "draft a");
        assert_eq!(app.product.recovery["a"].1["clientMessageId"], "receipt-a");
    }
    #[test]
    fn changing_bypass_scope_reloads_the_draft_without_stale_danger_flags() {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.agent = "agent".into();
        app.product.cwd = "C:/work".into();
        app.product.agents = vec![agent("agent")];
        app.product.prefs = json!({"bypassMemoryScope":"global","agentOptions":{"agent":{"danger":{"mode":"bypass"}}}});
        let base:Vec<ConfigOption>=serde_json::from_value(json!([{"id":"mode","name":"Permissions","category":"mode","currentValue":"safe","choices":[{"value":"safe","name":"Safe","danger":false},{"value":"bypass","name":"Bypass","danger":true}]}])).unwrap();
        app.product.options = base.clone();
        app.product
            .new_options
            .begin("agent", "C:/work", None, true);
        app.product.new_options.accept(
            &app.product.prefs,
            "agent",
            "C:/work",
            &mut app.product.options,
            false,
        );
        assert_eq!(app.product.new_options.selected["mode"], "bypass");
        app.pref("bypassMemoryScope", json!("project"));
        assert!(app.product.new_options.selected.is_empty());
        assert!(app.product.new_options.loading());
        app.receive_reply(
            app.product.next,
            json!({"options":base,"commands":[],"needsSession":false}),
        );
        assert!(
            app.product
                .new_options
                .submitted(&app.product.options)
                .is_empty()
        );
    }
    #[test]
    fn late_option_results_cannot_replace_a_newer_model_selection() {
        let mut app = Conversation::default();
        app.fetch("agents.options", json!({}), "options");
        let old = app.product.next;
        app.fetch("agents.options", json!({}), "options");
        let new = app.product.next;
        let result = |name: &str| json!({"options":[{"id":"model","name":"Model","category":"model","currentValue":name,"choices":[]}],"commands":[]});
        app.receive_reply(new, result("new"));
        app.receive_reply(old, result("old"));
        assert_eq!(app.product.options[0].current_value, "new");
        app.fetch("agents.options", json!({}), "options");
        let old = app.product.next;
        app.generation += 1;
        app.receive_reply(old, result("wrong thread"));
        assert_eq!(app.product.options[0].current_value, "new");
    }
    #[test]
    fn image_attachments_use_the_file_preview_wire_contract() {
        let mut app = Conversation::default();
        app.product.pending.insert(
            1,
            Pending::Attachment {
                thread: "chat".into(),
                path: "photo.png".into(),
                inline_images: true,
            },
        );
        let file = arco_proto::rpc::WorkspaceFileResult {
            path: "photo.png".into(),
            resolved_path: "C:/photo.png".into(),
            size_bytes: 4,
            content: arco_proto::rpc::FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: "data".into(),
            },
            review: None,
        };
        app.receive_reply(1, json!(file));
        assert!(
            matches!(&app.product.attachments["chat"][0],ContentBlock::Image{mime_type,data:Some(data),..} if mime_type=="image/png"&&data=="data")
        );
    }
    #[test]
    fn a_confirmed_fork_opens_its_returned_thread() {
        let mut app = Conversation::default();
        app.selected = "original".into();
        app.action("threads.fork", json!({"threadId":"original"}));
        let thread:ThreadSummary=serde_json::from_value(json!({"id":"codex:fork","agentId":"codex","nativeId":"fork","title":"Fork","updatedAt":0,"source":"cli","status":"idle","live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
        app.receive_reply(app.product.next, json!({"thread":thread}));
        assert_eq!(app.selected, "codex:fork");
        assert!(app.opening);
    }
    #[test]
    fn device_sign_in_retains_the_native_code_for_the_dialog() {
        let mut app = Conversation::default();
        app.action(
            "agents.authenticate",
            json!({"agentId":"codex","methodId":"device"}),
        );
        app.receive_reply(
            app.product.next,
            json!(arco_proto::rpc::AuthenticateResult {
                message: Some("Sign in".into()),
                url: None,
                code: Some("CODE".into())
            }),
        );
        assert_eq!(
            app.product.auth.as_ref().unwrap().code.as_deref(),
            Some("CODE")
        );
    }
    #[test]
    fn an_uncertain_queue_edit_restores_content_into_the_existing_draft() {
        let mut app = Conversation::default();
        app.drafts.insert("chat".into(), "existing".into());
        app.product.pending.insert(
            1,
            Pending::EditQueue {
                thread: "chat".into(),
                queue_id: "queued".into(),
                content: vec![ContentBlock::Text {
                    text: "queued text".into(),
                }],
            },
        );
        app.reject_reply(1, "delivery_unknown".into(), "Connection lost".into());
        assert_eq!(app.drafts["chat"], "existing\nqueued text");
        assert!(app.product.pending.is_empty());
    }
    #[test]
    fn recovering_the_original_send_keeps_a_newer_draft_and_attachments() {
        let mut app = Conversation::default();
        let image = |data: &str| ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(data.into()),
            uri: None,
        };
        let params = json!({"threadId":"chat","clientMessageId":"receipt-a","content":[ContentBlock::Text{text:"A".into()},image("A")]});
        app.product
            .recovery
            .insert("chat".into(), ("threads.send", params.clone()));
        app.drafts.insert("chat".into(), "B".into());
        app.product
            .attachments
            .insert("chat".into(), vec![image("B")]);
        assert!(app.recover_send("chat".into(), "threads.send", params));
        let id = app.product.next;
        assert!(
            matches!(&app.product.pending[&id],Pending::Sent{text,attachments,params,..} if text=="A"&&attachments==&vec![image("A")]&&params["recoverOnly"]==true)
        );
        app.receive_reply(id, json!({}));
        assert_eq!(app.drafts["chat"], "B");
        assert_eq!(app.product.attachments["chat"], [image("B")]);
    }
    #[test]
    fn stopping_the_core_preserves_an_unconfirmed_queue_edit() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.product.next = 1;
        app.fetch("settings.update", json!({}), "settings-write");
        app.product.pending.insert(
            1,
            Pending::EditQueue {
                thread: "chat".into(),
                queue_id: "q".into(),
                content: vec![ContentBlock::Text {
                    text: "kept".into(),
                }],
            },
        );
        app.update_model(crate::backend::Update::Stopped("Core stopped".into()));
        assert_eq!(app.drafts["chat"], "kept");
        assert!(app.product.pending.is_empty());
    }
}
