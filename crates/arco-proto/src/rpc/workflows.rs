use super::*;

pub const MAX_SEND_BACK_LIMIT: u32 = 100;

/// Legacy templates store values without categories. Use these known reasoning IDs only
/// when a model-specific catalogue is unavailable. A reported category takes precedence.
pub fn workflow_effort_id(id: &str) -> bool {
    matches!(
        id,
        "thought_level"
            | "thinking_level"
            | "thinking_effort"
            | "reasoning_effort"
            | "reasoningEffort"
            | "effort"
            | "thinking_budget"
    )
}

// --- workflows ---------------------------------------------------------------------------------

/// A step either runs an agent session or waits for the user's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowStepKind {
    Agent,
    Human,
}

/// One step of a workflow template, as drawn on the canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowStep {
    /// Unique within the template.
    pub id: String,
    pub title: String,
    pub kind: WorkflowStepKind,
    /// The task for an agent step, or the question shown on a human step.
    pub prompt: String,
    /// The agent that runs an agent step.
    #[serde(default)]
    pub agent_id: Option<String>,
    /// Option id to value for the step's session, such as model and reasoning effort.
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    /// Steps that start when this one is done. Several start at once.
    #[serde(default)]
    pub next: Vec<String>,
    /// Steps this one may send work back to when it does not pass. A review names in its
    /// verdict which of them each comment is for; only those are sent back.
    #[serde(default)]
    pub send_back: Vec<String>,
    /// How many rounds this step may send work back before the run pauses.
    #[serde(default = "default_send_back_limit")]
    pub send_back_limit: u32,
    /// Send this step's comments with the work it sends back.
    #[serde(default = "default_true")]
    pub carry_feedback: bool,
    /// Canvas position. Opaque to the core.
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
}

fn default_send_back_limit() -> u32 {
    3
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTemplate {
    pub id: String,
    pub name: String,
    /// Steps that start when a run starts. Empty means the steps no other step leads to.
    #[serde(default)]
    pub start: Vec<String>,
    pub steps: Vec<WorkflowStep>,
    #[serde(default)]
    #[ts(type = "number")]
    pub updated_at: i64,
    /// A saved team. Only teams with an explicit custom graph also use `steps` and `start`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team: Option<WorkflowTeam>,
}

/// Fixed role IDs of a team. Specialists use their own IDs.
pub const TEAM_COORDINATOR: &str = "coordinator";
pub const TEAM_SYNTHESIS: &str = "synthesis";
pub const TEAM_AUTHOR: &str = "author";
pub const TEAM_VERIFIER: &str = "verify";
pub const TEAM_REVIEWER: &str = "review";
pub const TEAM_ACCEPTANCE: &str = "accept";
pub const MAX_TEAM_SPECIALISTS: usize = 6;

/// The roles of a team. Each reuses a workflow step for its title, brief (`prompt`), agent,
/// options and limit. Edges are left empty: the host derives them from the team policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTeam {
    /// A standalone directory entry with one callable specialist and no runnable team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub profile_only: Option<bool>,
    /// If enabled, the coordinator dispatches specialists before the custom delivery graph.
    /// Missing on older saved graphs, which start directly at their own roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_coordination: Option<bool>,
    /// Let the coordinator compare specialist reports and request bounded revisions before synthesis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub consensus: Option<bool>,
    /// The template's graph is available for custom launches, independently of the fixed roles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom: Option<bool>,
    /// Chooses specialists or proposes assignments for the user to confirm.
    pub coordinator: WorkflowStep,
    /// 1 to 6 specialists in roster order.
    pub specialists: Vec<WorkflowStep>,
    /// Pinned roles participate whenever their mode is active. Pins belong to this team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required_specialists: Option<Vec<String>>,
    /// Alternative names for mentions. IDs and canonical titles stay unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_aliases: Option<BTreeMap<String, String>>,
    /// User-defined directory categories, keyed by local specialist ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_types: Option<BTreeMap<String, String>>,
    /// Per-specialist participation. Missing entries participate in all coordinated modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_modes: Option<BTreeMap<String, WorkflowTeamMode>>,
    /// Local role IDs mapped to shared definitions. Omitted for teams without links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_links: Option<BTreeMap<String, String>>,
    /// The brief of the analysis synthesis. It runs with the coordinator's agent and options.
    pub synthesis: WorkflowStep,
    pub author: WorkflowStep,
    pub verifier: WorkflowStep,
    /// Its `sendBackLimit` bounds the automated send-backs of the whole run.
    pub reviewer: WorkflowStep,
    /// A human step. Its `sendBackLimit` bounds the manual send-backs.
    pub acceptance: WorkflowStep,
}

impl WorkflowTemplate {
    pub fn profile_only(&self) -> bool {
        self.team
            .as_ref()
            .is_some_and(|t| t.profile_only == Some(true))
    }

    /// Project a saved role onto a single independent step without changing its definition.
    pub fn focus_specialist(&mut self, id: &str) -> bool {
        let Some(team) = &mut self.team else {
            return false;
        };
        let Some(mut step) = team.specialists.iter().find(|s| s.id == id).cloned() else {
            return false;
        };
        step.id = "solo".into();
        while team.specialists.iter().any(|s| s.id == step.id) {
            step.id.push('_');
        }
        self.name = step.title.clone();
        team.custom = Some(true);
        team.custom_coordination = None;
        team.specialist_links = None;
        self.start = vec![step.id.clone()];
        self.steps = vec![step];
        true
    }
}

impl WorkflowTeam {
    pub fn coordinates_custom(&self) -> bool {
        self.custom_coordination == Some(true) && self.profile_only != Some(true)
    }

    pub fn required(&self, id: &str) -> bool {
        self.required_specialists
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|s| s == id))
    }
    /// Consultation compares independent specialist roles, even when they use the same model.
    pub fn can_consult(&self) -> bool {
        self.specialists
            .iter()
            .filter(|s| self.participates(&s.id, WorkflowTeamMode::Analysis))
            .nth(1)
            .is_some()
    }

    pub fn participates(&self, id: &str, mode: WorkflowTeamMode) -> bool {
        self.specialist_modes
            .as_ref()
            .and_then(|m| m.get(id))
            .is_none_or(|&m| m == mode)
    }

    /// A first link names a particular saved role and revision. Titles are never identifiers.
    pub fn specialist_key(&self, template: &WorkflowTemplate, id: &str) -> String {
        self.specialist_links
            .as_ref()
            .and_then(|m| m.get(id))
            .cloned()
            .unwrap_or_else(|| format!("{}:{}:{}", template.id, id, template.updated_at))
    }
}

/// Chosen for each run. Only implementation runs an author.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowTeamMode {
    Analysis,
    Implementation,
    Custom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TeamRoute {
    #[default]
    Adaptive,
    Delegate,
    Consult,
    ParallelReview,
    Direct,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TeamReview {
    ByDiff,
    #[default]
    UntilPass,
    Once,
    Fixed(u32),
    Dimensions(Vec<String>),
}

impl TeamReview {
    pub fn required(&self) -> u32 {
        match self {
            Self::Fixed(n) => *n,
            Self::Dimensions(items) => items.len() as u32,
            _ => 1,
        }
    }
}

/// A launch-only access ceiling. The host resolves inheritance against the named conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TeamLaunchAccess {
    Inherit(String),
    Read,
    Ask,
    Edits,
    Full,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct TeamPolicy {
    /// Replace the eligible pinned specialists for this run. An empty list clears the pins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required_specialists: Option<Vec<String>>,
    /// Override individual automatic returns for this run only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_limits: Option<BTreeMap<String, u32>>,
    /// Override the saved discussion setting for this launch only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub consensus: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub access: Option<TeamLaunchAccess>,
    /// Per-launch reasoning choices keyed by participating role, never arbitrary agent options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub efforts: Option<BTreeMap<String, String>>,
    /// Launch-only argv, entered and confirmed by the user. Never read from a template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub check: Option<String>,
    /// Parallel implementation briefs, each on an explicitly requested detached worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub writers: Option<Vec<String>>,
    pub route: TeamRoute,
    pub review: TeamReview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_revisions: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TeamAssignment {
    pub role: String,
    pub task: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TeamReviewRecord {
    pub turn: u32,
    pub pass_index: u32,
    pub verdict: String,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowTeamRole {
    Custom,
    Coordinator,
    Specialist,
    Synthesis,
    Author,
    Verifier,
    Reviewer,
    Acceptance,
}

/// What a role's settings allow, as far as Arco can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowAccess {
    /// Known read-only settings.
    Read,
    /// Asks the user before changes.
    Asks,
    /// May change files or run commands without asking.
    Writable,
    /// Arco cannot tell from the agent's settings.
    Unknown,
}

/// One role as it would run, or runs, in a team launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTeamMember {
    pub role_id: String,
    pub role: WorkflowTeamRole,
    pub title: String,
    /// None for the human acceptance.
    pub agent_id: Option<String>,
    /// The signed-in account the session uses, when the agent names one.
    pub account: Option<String>,
    /// The option values the session is started with.
    pub options: BTreeMap<String, String>,
    pub access: WorkflowAccess,
    /// True only when Magpie confirms Full Access for its overloaded full-access mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub magpie_full_access: Option<bool>,
    /// A plan mode that the agent may leave for edits once the user approves.
    pub plan_note: bool,
    /// The user must confirm this role before the run starts.
    pub needs_confirmation: bool,
    /// Runs only if the coordinator selects it, or for the analysis synthesis, if it selects anyone.
    pub conditional: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTeamPreviewParams {
    /// Select a single saved specialist for a delegated child session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub policy: Option<TeamPolicy>,
    pub template_id: String,
    #[ts(type = "number")]
    pub template_updated_at: i64,
    pub cwd: String,
    pub mode: WorkflowTeamMode,
    /// Role ID to a model the role's agent offers, for this launch only.
    #[serde(default)]
    pub models: BTreeMap<String, String>,
}

/// The effective roster of a launch. A start must name its `token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTeamPreview {
    /// Reasoning menus resolved for the selected models in this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort_options: Option<BTreeMap<String, crate::ConfigOption>>,
    /// Role IDs whose selected model still needs a prepared reasoning catalogue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort_pending: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub policy: Option<TeamPolicy>,
    pub template_id: String,
    #[ts(type = "number")]
    pub template_updated_at: i64,
    pub cwd: String,
    pub mode: WorkflowTeamMode,
    pub models: BTreeMap<String, String>,
    pub members: Vec<WorkflowTeamMember>,
    /// Automated send-backs of the review for the whole run.
    pub send_back_limit: u32,
    /// Manual send-backs of the acceptance.
    pub acceptance_limit: u32,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct WorkflowTeamStart {
    /// User-visible choice to share the initiating chat's text with this team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_origin_context: Option<bool>,
    /// The conversation that launched this task. Never inferred from a project path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin_thread_id: Option<String>,
    /// Select a single saved specialist for a delegated child session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub specialist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub confirm_execution: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub policy: Option<TeamPolicy>,
    pub mode: WorkflowTeamMode,
    /// The shared task. Every role receives it.
    pub task: String,
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    /// Role ID to a user-authored supplement, sent only to that role.
    #[serde(default)]
    pub supplements: BTreeMap<String, String>,
    /// The `token` of the preview the user confirmed.
    pub preview: String,
    /// Every role of that preview that needs confirmation.
    #[serde(default)]
    pub acknowledged: Vec<String>,
}

/// A setting of a step session that differs from the agreed one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSettingDrift {
    pub step_id: String,
    pub setting: String,
    pub agreed: Option<String>,
    pub current: Option<String>,
}

/// The team part of a run. The graph in `template` holds only the coordinator until the plan is
/// accepted, then exactly the selected roles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunTeam {
    /// The text snapshot is stored once on the host, outside status events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_messages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_truncated: Option<bool>,
    /// The conversation that launched this task. Never inferred from a project path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin_thread_id: Option<String>,
    /// True after the user explicitly submitted the report to the origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub result_sent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub evidence: Option<TeamEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub policy: Option<TeamPolicy>,
    /// Proposed tasks wait for an explicit, versioned dispatch before becoming steps.
    #[serde(default)]
    pub assignments: Vec<TeamAssignment>,
    #[serde(default)]
    pub passed_reviews: u32,
    #[serde(default)]
    pub review_records: Vec<TeamReviewRecord>,
    pub mode: WorkflowTeamMode,
    /// The confirmed roster. Never changes during the run.
    pub members: Vec<WorkflowTeamMember>,
    pub preview: String,
    /// Specialists the coordinator selected, in roster order. Written once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selection: Option<Vec<String>>,
    /// The step whose answer is the analysis result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub result_step: Option<String>,
    /// Settings per step after explicit changes in its session, the roster's before that.
    #[serde(default)]
    pub settings: BTreeMap<String, BTreeMap<String, String>>,
    /// Effective Magpie grants changed in a session after launch, keyed by step ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub magpie_grants: Option<BTreeMap<String, bool>>,
    /// Steps whose last message may have reached the agent. Continue needs `notDelivered`.
    #[serde(default)]
    pub unknown_delivery: Vec<String>,
    /// Steps whose message waits in their session's queue.
    #[serde(default)]
    pub queued: Vec<String>,
    /// Steps with a condensed display preview. Downstream reports have a separate budget.
    #[serde(default)]
    pub truncated: Vec<String>,
    /// The reason the review reported an external blockage, until Continue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<String>,
    /// Settings that paused a step before a write.
    #[serde(default)]
    pub drift: Vec<WorkflowSettingDrift>,
    /// What each send-back asked for, oldest first, kept after its step has taken it. A step
    /// consumes its feedback, so this is where the reason of a past send-back stays readable.
    #[serde(default)]
    pub send_back_notes: Vec<WorkflowSendBackNote>,
}

/// One send-back of a team run, as the review or the user gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSendBackNote {
    pub from_step: String,
    pub to_step: String,
    /// The send-back round of `from_step`, from 1.
    pub round: u32,
    pub comments: Vec<String>,
    /// Sent back by the user at a human step rather than by a review's verdict.
    pub manual: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowStepStatus {
    /// Not reached yet, or reached again and waiting for its inputs.
    Pending,
    /// About to start or continue; its session is being created or written to.
    Queued,
    Running,
    /// The step's session waits for a permission or an answer from the user.
    AwaitingInput,
    /// A human step waits for approve or send back.
    AwaitingDecision,
    /// A review did not pass and is sending work back.
    Rejected,
    /// A review waits for the steps it sent back.
    AwaitingFix,
    /// Paused until the user acts; `WorkflowRun::attention` says why.
    NeedsAttention,
    Done,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowRunStatus {
    Running,
    /// At least one step waits for the user.
    NeedsAttention,
    Done,
    Stopped,
}

/// What the user can do about a paused step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowRemedy {
    /// Raise the step's send-back limit; the run continues.
    RaiseLimit,
    /// Decide pass or send back by hand (an unreadable verdict).
    Decide,
    /// Ask the step's session to continue (after an error, a stop or a restart).
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowAttention {
    pub step_id: String,
    pub reason: String,
    pub remedy: WorkflowRemedy,
}

/// Comments a review gave one step it sent back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowFeedback {
    pub from_step: String,
    pub comments: Vec<String>,
    /// Which send-back round of `from_step` this is, from 1.
    pub round: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowStepState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub metrics: Option<WorkflowMetrics>,
    pub step_id: String,
    pub status: WorkflowStepStatus,
    /// The step's session. One per step: later rounds continue it.
    pub thread_id: Option<String>,
    /// The step's own folder when it runs in a separate worktree.
    pub cwd: Option<String>,
    /// How many times the step was started or continued.
    pub rounds: u32,
    /// How many times reviews sent work back to this step.
    pub sent_back: u32,
    /// Rounds this step has sent work back, counted against its `sendBackLimit`.
    pub send_back_used: u32,
    /// Feedback the step must address in its next round.
    pub feedback: Vec<WorkflowFeedback>,
    /// Retain a rejected delivery until the user retries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_message: Option<String>,
    /// A display preview of the last answer, up to 4 KiB. The host forwards longer reports separately.
    pub result: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRun {
    pub id: String,
    /// The template as it was when the run started, with limits changed during the run.
    pub template: WorkflowTemplate,
    pub cwd: String,
    /// Optional task text the user gave when starting the run; every agent step receives it.
    pub task: Option<String>,
    /// Private to each step's initial instruction, keyed by stable step ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step_tasks: Option<BTreeMap<String, String>>,
    pub status: WorkflowRunStatus,
    pub steps: Vec<WorkflowStepState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team: Option<WorkflowRunTeam>,
    /// Send-backs per edge, keyed `from>to`.
    pub send_backs: BTreeMap<String, u32>,
    /// Steps waiting for the user, oldest first.
    pub attention: Vec<WorkflowAttention>,
    pub archived: bool,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

impl WorkflowRun {
    /// Return the report producers for every terminal branch in stable template order.
    /// A human approval contributes its upstream reports. Ignore review back-edges.
    pub fn delivery_steps(&self) -> Vec<&WorkflowStep> {
        let steps = &self.template.steps;
        if let Some(team) = &self.team {
            let result = team
                .result_step
                .as_deref()
                .or_else(|| (team.mode == WorkflowTeamMode::Implementation).then_some(TEAM_AUTHOR));
            if let Some(id) = result {
                return steps.iter().find(|s| s.id == id).into_iter().collect();
            }
            if team.mode != WorkflowTeamMode::Custom {
                return Vec::new();
            }
        }
        let mut incoming = std::collections::HashMap::<&str, Vec<usize>>::new();
        let mut stack = Vec::new();
        for (index, step) in steps.iter().enumerate() {
            if step.next.is_empty() {
                stack.push(index);
            }
            for child in &step.next {
                incoming.entry(child).or_default().push(index);
            }
        }
        let mut seen = vec![false; steps.len()];
        while let Some(index) = stack.pop() {
            if std::mem::replace(&mut seen[index], true) {
                continue;
            }
            if steps[index].kind == WorkflowStepKind::Human
                && let Some(parents) = incoming.get(steps[index].id.as_str())
            {
                stack.extend(parents.iter().copied());
            }
        }
        steps
            .iter()
            .zip(seen)
            .filter_map(|(s, end)| {
                (end && s.kind == WorkflowStepKind::Agent
                    && (self.team.is_none() || s.id != TEAM_COORDINATOR))
                    .then_some(s)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTemplatesResult {
    pub templates: Vec<WorkflowTemplate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTemplateParams {
    pub template: WorkflowTemplate,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTemplateIdParams {
    pub template_id: String,
}

/// Older hosts reject the object form instead of ignoring its per-step instructions.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(untagged, deny_unknown_fields)]
#[ts(export)]
pub enum WorkflowTask {
    Shared(String),
    Scoped {
        shared: Option<String>,
        steps: BTreeMap<String, String>,
    },
    /// Starts a saved team. Older hosts reject this object.
    Team {
        team: WorkflowTeamStart,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct WorkflowStartParams {
    pub template_id: String,
    /// The revision shown when the user confirmed the run.
    #[ts(type = "number")]
    pub template_updated_at: Option<i64>,
    pub cwd: String,
    pub task: Option<WorkflowTask>,
    /// Run each parallel agent branch in its own detached worktree. The client lists the
    /// worktrees and asks the user before setting this.
    pub isolate_parallel: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct WorkflowRunsParams {
    /// The conversation that launched this task. Never inferred from a project path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin_thread_id: Option<String>,
    pub project_path: Option<String>,
    pub include_archived: Option<bool>,
    pub before_id: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunsResult {
    /// Newest first.
    pub runs: Vec<WorkflowRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_before: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunResult {
    pub run: WorkflowRun,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowRunIdParams {
    pub run_id: String,
}

/// Fetch only the completed revision whose results the user is viewing.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct WorkflowDeliveryParams {
    pub run_id: String,
    #[ts(type = "number")]
    pub run_version: i64,
}

/// The same ordered report bodies as the return to the original chat.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDelivery {
    pub run_id: String,
    #[ts(type = "number")]
    pub run_version: i64,
    pub reports: Vec<WorkflowDeliveryReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowDeliveryReport {
    pub step_id: String,
    pub title: String,
    pub body: String,
    pub truncated: bool,
    pub terminal: bool,
    /// Bounded document references from the saved report before the shared return budget.
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[ts(optional_fields)]
pub struct WorkflowStepParams {
    pub run_id: String,
    pub step_id: String,
    /// The user checked the agent's history and found no submission of the step's last message.
    /// Required to resend a message whose delivery is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_delivered: Option<bool>,
    /// Team controls always name the run's updatedAt as displayed to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number")]
    pub run_version: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowDecision {
    Integrate,
    /// Append a user-written task to the specialist stage, before the join starts.
    AddTask {
        role: String,
        task: String,
    },
    /// Explicitly acknowledge a report without a host-side command.
    AcceptReport,
    Approve,
    Dispatch,
    SendBack,
    /// A distinct decision prevents older hosts from silently sending to every target.
    SendBackTo {
        target: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct WorkflowDecideParams {
    pub run_id: String,
    pub step_id: String,
    pub decision: WorkflowDecision,
    /// What the user typed for the steps sent back. Sent to them unchanged after the label.
    pub note: Option<String>,
    /// The run's `updatedAt` the decision was made on. Team runs require it, so that a late
    /// decision cannot settle a later round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number")]
    pub run_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSetLimitParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub run_version: Option<i64>,
    pub run_id: String,
    pub step_id: String,
    pub limit: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowArchiveParams {
    pub run_id: String,
    pub archived: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowMetrics {
    #[ts(type = "number")]
    pub elapsed_ms: u64,
    #[ts(type = "number | null")]
    pub input: Option<u64>,
    #[ts(type = "number | null")]
    pub output: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TeamEvidence {
    pub fingerprint: String,
    pub head: Option<String>,
    pub files: u32,
    pub topics: Vec<String>,
    pub exit_code: Option<i32>,
    pub failure: Option<String>,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
}
