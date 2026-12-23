use super::*;

// ---------------------------------------------------------------------------------------------
// Timeline items
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        /// Base64 payload. Either `data` or `uri` is set. Empty when the page left it out.
        data: Option<String>,
        uri: Option<String>,
    },
    /// A file or directory the user mentioned or attached by path.
    File {
        path: String,
        name: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    /// A sub-agent or task spawned by the agent itself.
    Agent,
    Mcp,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    /// Stopped before it finished.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum ToolContent {
    Text {
        text: String,
    },
    /// A file change. Agents report either both texts or a unified diff.
    Diff {
        path: String,
        old_text: Option<String>,
        new_text: Option<String>,
        unified: Option<String>,
    },
    Terminal {
        command: Option<String>,
        cwd: Option<String>,
        output: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_deferred: Option<bool>,
        exit_code: Option<i32>,
    },
    Image {
        mime_type: String,
        /// Base64 payload. Empty when the page left it out.
        data: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ToolLocation {
    pub path: String,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ToolCall {
    pub call_id: String,
    pub kind: ToolKind,
    /// The agent's own tool name (`Bash`, `shell`, `run_command`, `mcp__server__tool`, ...).
    pub name: Option<String>,
    pub title: String,
    pub status: ToolStatus,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub content: Vec<ToolContent>,
    pub locations: Vec<ToolLocation>,
    /// Sessions of other agents that this call started (for example a `codex exec` run).
    pub child_thread_ids: Vec<String>,
}

impl ToolCall {
    pub fn append_output(&mut self, delta: &str) -> (usize, usize) {
        let text = if let Some(ToolContent::Terminal { output, .. }) = self.content.first_mut() {
            output
        } else {
            if !matches!(self.content.last(), Some(ToolContent::Text { .. })) {
                self.content.push(ToolContent::Text {
                    text: String::new(),
                });
            }
            let Some(ToolContent::Text { text }) = self.content.last_mut() else {
                unreachable!()
            };
            text
        };
        let before = text.len();
        text.push_str(delta);
        (before, text.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlanEntry {
    pub content: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PermissionOption {
    pub id: String,
    pub label: String,
    pub kind: PermissionOptionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QuestionChoice {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Question {
    pub id: String,
    pub header: Option<String>,
    pub text: String,
    pub choices: Vec<QuestionChoice>,
    pub multi_select: bool,
    pub allow_free_text: bool,
    /// Unanswered optional questions are omitted from the answer map.
    #[serde(default)]
    pub optional: bool,
}

#[test]
fn legacy_questions_remain_required() {
    let mut raw = serde_json::json!({"id":"q", "text":"Which?", "choices":[],
        "multiSelect":false, "allowFreeText":true});
    assert!(
        !serde_json::from_value::<Question>(raw.clone())
            .unwrap()
            .optional
    );
    raw["optional"] = serde_json::json!(true);
    assert!(serde_json::from_value::<Question>(raw).unwrap().optional);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum RequestBody {
    /// The agent wants to run a tool and asks first.
    Permission { options: Vec<PermissionOption> },
    /// The agent asks the user to choose or answer.
    Questions { questions: Vec<Question> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum RequestResolution {
    Selected {
        option_id: String,
    },
    /// Answers keyed by question id.
    Answered {
        answers: BTreeMap<String, Vec<String>>,
    },
    Cancelled,
}

/// Something the agent is waiting on the user for. Stays in the timeline after it is resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InteractionRequest {
    pub request_id: String,
    /// The tool call this request is about, when there is one.
    pub call_id: Option<String>,
    pub title: String,
    pub detail: Option<String>,
    pub body: RequestBody,
    pub resolution: Option<RequestResolution>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StopReason {
    EndTurn,
    Cancelled,
    MaxTokens,
    Refusal,
    Error,
}
