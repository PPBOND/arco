use crate::{Conversation, assets};
use arco_proto::{
    AgentInfo, ConfigOption, ContentBlock, MentionTarget, Project, QueuedMessage, SlashCommand,
    ThreadSummary, ThreadUsage,
};
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

mod asked;
mod find;
pub(crate) use asked::{Asked, Refusal, answer};
pub(crate) use find::FindResults;

/// What a switch asks the core for before the message goes out.
pub enum PreviewStep {
    Preview,
    /// The list of models is outdated.
    Options,
    Targets,
}

pub enum Pending {
    UsageBoard(u64),
    Download,
    Workspace(WorkspaceRequest),
    Workflow(crate::workflows::Request),
    Settings(SettingsRequest),
    Suggestions(SuggestionsRequest),
    Catalogue(CatalogueRequest),
    ConversationUsage(String, u64),
    ActiveMember(String, u64),
    RestoreLast(String),
    Bindings(Vec<String>),
    Past(String, u64),
    ConversationHealth(String, u64),
    ReservationStatus(String, u64),
    RoutePreview(String, Value, PreviewStep),
    RecoveredBody(String),
    SideControl {
        chat: u64,
        entry: u64,
    },
    SideQuestion {
        chat: u64,
        entry: u64,
    },
    History {
        epoch: u64,
        dry_run: bool,
    },
    /// The whole message being edited, whose page left its images out.
    EditedMessage {
        epoch: u64,
    },
    Child {
        epoch: u64,
        read: crate::child::Read,
    },
    Option(OptionChange),
    Data(&'static str, u64, u64),
    InlineImage(crate::inline_images::Key),
    ImageSizes(Vec<crate::inline_images::Key>),
    Sent {
        thread: String,
        text: String,
        cleared_text: bool,
        // Non-text blocks before any extra @path hints in the immutable request.
        attachments: usize,
        reviews: Vec<crate::review::Draft>,
        replies: Vec<crate::replies::Reply>,
        method: &'static str,
        params: std::sync::Arc<Value>,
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
    /// A chunk of a file an HTML preview's page asked for, by its request in the browser.
    #[cfg(windows)]
    Asset(u64),
    /// Whoever asked waits for the answer itself.
    Asked(asked::Reply),
}

pub enum WorkspaceRequest {
    WorkspaceFiles {
        cwd: String,
        read: crate::workspace::files::Read,
    },
    Worktrees(String),
    GitBranches(String),
    CreateWorktree {
        cwd: String,
        base: Option<String>,
        generation: u64,
    },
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
    Context {
        generation: u64,
        snapshot: String,
        old_line: u32,
        new_line: u32,
        count: u32,
    },
}

pub enum SettingsRequest {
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
}

pub enum SuggestionsRequest {
    Preload(preload::Request),
    MenuModels(Box<preload::MenuRead>),
    ConversationPage(String, u64),
    SlashCatalog(u64),
    SwitchTargets,
    /// What an agent offers for a task, by itself or with one of its models.
    Offer {
        epoch: u64,
        agent: String,
        model: Option<String>,
    },
    Completion {
        epoch: u64,
        request: u64,
        files: bool,
    },
}

pub enum CatalogueRequest {
    LinkedChildren {
        generation: u64,
        started: u64,
        cursor: Option<String>,
    },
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
    Working {
        requested: Vec<String>,
        started: u64,
    },
    Page {
        scope: crate::catalogue::Scope,
        revision: u64,
        started: u64,
    },
}
pub struct OptionChange {
    thread: String,
    agent: String,
    cwd: String,
    option: ConfigOption,
    value: String,
    /// The value shown before this change, or reported since.
    previous: String,
    /// The conversation reported this change, so later reports are newer.
    reported: bool,
    model: String,
    generation: u64,
    revision: u64,
    snapshot_revision: u64,
}
#[derive(Clone)]
pub enum ToolLoad {
    Loading,
    Failed(String),
}

#[derive(Default)]
pub struct AnswerDraft {
    pub error: Option<String>,
    pub focus_free: bool,
    pub free_input: Option<(usize, cpui::Response)>,
    /// CPUI groups radio controls by the address of their shared value.
    pub radio: bool,
    pub expanded: bool,
    pub page: usize,
    pub selected: BTreeMap<String, Vec<String>>,
    pub free: HashMap<String, String>,
}

#[cfg(test)]
#[path = "option_refresh_tests.rs"]
mod option_refresh_tests;

mod pane;
mod preload;
mod state;
pub(crate) use pane::{Pane, Revisions};
pub(crate) use state::StopRequest;
pub struct Product {
    pub(crate) preload: preload::Preload,
    pub(crate) option_read: Option<Box<preload::OptionRead>>,
    pub(crate) composer: state::Composer,
    pub(crate) continuity: state::Continuity,
    pub(crate) finder: state::MessageFinder,
    pub(crate) host: state::Host,
    pub(crate) updates: state::Updates,
    pub(crate) tools: state::ToolViews,
    pub(crate) catalogue: state::Catalogue,
    pub(crate) sidebar: state::Sidebar,
    pub(crate) usage_board: crate::usage_board::Board,
    pub(crate) worktrees: state::WorktreeState,
    pub(crate) dialogs: state::Dialogs,
    pub(crate) theme: state::ThemeEditor,
    pub notices: crate::notices::Notices,
    pub history_edit: crate::history_actions::Edit,
    pub ready: bool,
    pub prefs: Value,
    pub settings: Value,
    pub(crate) settings_loaded: bool,
    /// They changed since they were last asked for.
    pub(crate) settings_changed: bool,
    /// Whether conversations may start children, as the core last confirmed it.
    pub(crate) child_sessions: Option<bool>,
    pub agents: Vec<AgentInfo>,
    pub(crate) focused: bool,
    pub(crate) accounts: crate::settings::agents::Accounts,
    pub(crate) harnesses: crate::settings::harnesses::Harnesses,
    pub options: Vec<ConfigOption>,
    pub(crate) options_snapshot_revision: u64,
    pub(crate) model_catalog: crate::chat::ModelCatalog,
    pub commands: Vec<SlashCommand>,
    pub queue: Vec<QueuedMessage>,
    pub usage: ThreadUsage,
    pub thread: Option<ThreadSummary>,
    pub agent: String,
    pub cwd: String,
    pub new_options: crate::options::Draft,
    pub new_thread_open: bool,
    pub(crate) new_draft_key: String,
    ordinary_agent: Option<String>,
    pub option_edits: HashMap<(String, String), u64>,
    pub(crate) usage_view: crate::completions::UsageView,
    pub completions: crate::completions::State,
    pub side_questions: crate::side_questions::State,
    pub search: crate::search::Search,
    pub settings_page: Option<String>,
    pub(crate) workflows: crate::workflows::State,
    pub(crate) mcp: Option<Box<crate::settings::mcp::Center>>,
    pub pending: HashMap<u64, Pending>,
    pub next: u64,
    pub recovery: HashMap<String, (&'static str, Value)>,
    pub pending_sends: HashSet<String>,
    pub(crate) revisions: Revisions,
    pub connected: bool,
    pub resize_prefs: serde_json::Map<String, Value>,
    pub(crate) pref_store: crate::preferences::Store,
}

impl Default for Product {
    fn default() -> Self {
        Self {
            composer: Default::default(),
            continuity: Default::default(),
            finder: Default::default(),
            host: Default::default(),
            updates: Default::default(),
            tools: Default::default(),
            catalogue: Default::default(),
            sidebar: Default::default(),
            usage_board: Default::default(),
            worktrees: Default::default(),
            dialogs: Default::default(),
            theme: Default::default(),
            notices: Default::default(),
            history_edit: Default::default(),
            ready: false,
            prefs: json!({}),
            settings: json!({}),
            settings_loaded: false,
            settings_changed: false,
            child_sessions: None,
            agents: Vec::new(),
            focused: false,
            accounts: Default::default(),
            harnesses: Default::default(),
            options: Vec::new(),
            options_snapshot_revision: 0,
            model_catalog: Default::default(),
            commands: Vec::new(),
            queue: Vec::new(),
            usage: ThreadUsage::default(),
            thread: None,
            agent: String::new(),
            cwd: String::new(),
            new_options: Default::default(),
            preload: Default::default(),
            option_read: None,
            new_thread_open: false,
            new_draft_key: String::new(),
            ordinary_agent: None,
            option_edits: HashMap::new(),
            usage_view: Default::default(),
            completions: Default::default(),
            side_questions: Default::default(),
            search: Default::default(),
            settings_page: None,
            workflows: Default::default(),
            mcp: None,
            pending: HashMap::new(),
            next: 0,
            recovery: HashMap::new(),
            pending_sends: HashSet::new(),
            revisions: Default::default(),
            connected: false,
            resize_prefs: serde_json::Map::new(),
            pref_store: Default::default(),
        }
    }
}
impl Product {
    pub(crate) fn leave_child_draft(&mut self) {
        if let Some(agent) = self.ordinary_agent.take() {
            self.agent = agent;
        }
        self.new_draft_key.clear();
    }

    pub(crate) fn new_parent(&self) -> Option<&str> {
        self.new_draft_key.strip_prefix(":child:")
    }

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

mod commands;
mod dialogs;
mod failures;
mod preferences;
mod responses;
mod submission;
mod switching;
pub(crate) use submission::FirstSend;
pub(crate) use switching::Switching;
mod threads;

#[cfg(test)]
mod tests;
