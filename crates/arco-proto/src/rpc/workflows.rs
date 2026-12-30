use super::*;

pub const MAX_SEND_BACK_LIMIT: u32 = 100;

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
    /// The last answer of the step's session, cut to 4 KiB. Later steps receive it.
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

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowStepParams {
    pub run_id: String,
    pub step_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowDecision {
    Approve,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSetLimitParams {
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
