use super::*;

// --- threads -----------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadsListParams {
    pub project_path: Option<String>,
    pub agent_ids: Option<Vec<String>>,
    pub sources: Option<Vec<ThreadSource>>,
    /// Only the sessions started by this thread.
    pub parent_id: Option<String>,
    /// Include sessions that have a parent in a flat listing. Default false: they are reached through the parent.
    pub include_children: Option<bool>,
    /// Include automated or internal background sessions (`ThreadSummary.internal`). Default false.
    pub include_internal: Option<bool>,
    pub include_archived: Option<bool>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadsListResult {
    /// Newest first.
    pub threads: Vec<ThreadSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadOpenParams {
    pub thread_id: String,
    /// How many of the newest items to return. Default 200.
    pub limit: Option<u32>,
    pub defer_terminal_output: Option<bool>,
    /// Leaves the data of larger embedded images empty. `threads.readImage` reads one.
    pub defer_images: Option<bool>,
}

/// Opening a thread also subscribes the connection to its `thread.event`s after `seq`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadOpenResult {
    pub thread: ThreadSummary,
    /// Oldest first.
    pub items: Vec<Item>,
    /// All unresolved requests, independent of the history page and its cursor.
    #[serde(default)]
    pub pending_requests: Vec<Item>,
    pub has_more: bool,
    #[ts(type = "number")]
    pub seq: u64,
    pub options: Vec<ConfigOption>,
    pub commands: Vec<SlashCommand>,
    pub usage: ThreadUsage,
    #[serde(default)]
    pub queue: Vec<QueuedMessage>,
}

impl ThreadOpenResult {
    /// Merge pending requests into the items after recording the history page's cursor.
    pub fn merge_pending_requests(&mut self) {
        if self.pending_requests.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_requests);
        let ids: std::collections::HashSet<_> =
            pending.iter().map(|item| item.id.as_str()).collect();
        self.items.retain(|item| !ids.contains(item.id.as_str()));
        self.items.extend(pending);
        self.items.sort_by_key(|item| item.ordinal);
    }
}

#[test]
fn pending_request_merge_skips_empty_and_replaces_duplicate_items() {
    let mut page: ThreadOpenResult = serde_json::from_value(serde_json::json!({
        "thread":{"id":"test:1","nativeId":"1","agentId":"test","title":"Test","updatedAt":1,
            "source":"desktop","status":"running","live":true,"resumable":true,"childCount":0,"archived":false},
        "items":[
            {"id":"latest","ordinal":9,"type":"request","requestId":"latest","title":"Latest","body":{"type":"permission","options":[]}},
            {"id":"duplicate","ordinal":5,"type":"request","requestId":"duplicate","title":"Old title","body":{"type":"permission","options":[]}}
        ],
        "hasMore":true,"seq":7,"options":[],"commands":[],"usage":ThreadUsage::default()
    })).unwrap();
    let original = page.items.clone();
    page.merge_pending_requests();
    assert_eq!(page.items, original);
    let mut pending = original[1].clone();
    if let crate::ItemKind::Request(request) = &mut pending.kind {
        request.title = "Current title".into();
    }
    let mut older = pending.clone();
    older.id = "older".into();
    older.ordinal = 1;
    page.pending_requests = vec![pending.clone(), older];
    page.merge_pending_requests();
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.ordinal)
            .collect::<Vec<_>>(),
        [1, 5, 9]
    );
    assert_eq!(page.items[1], pending);
    assert!(page.pending_requests.is_empty());
    assert!(page.has_more);
    assert_eq!(page.seq, 7);
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadIdParams {
    pub thread_id: String,
}

pub const THREAD_LOOKUP_LIMIT: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadLookupParams {
    pub thread_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadDetachParams {
    pub thread_id: String,
    /// Detach even when processes started during the latest turn are still running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadItemsParams {
    pub thread_id: String,
    /// Return items with an ordinal below this one.
    #[ts(type = "number")]
    pub before: u64,
    pub limit: Option<u32>,
    pub defer_terminal_output: Option<bool>,
    /// As in `threads.open`.
    pub defer_images: Option<bool>,
    // The sequence of the open snapshot that supplied the ordinal.
    #[ts(type = "number", optional)]
    pub snapshot_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadItemsResult {
    pub items: Vec<Item>,
    pub has_more: bool,
    // Events through this sequence are included for the returned items only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub seq: Option<u64>,
}

/// `threads.readImage`: an image that a message or tool call embeds.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadImageParams {
    pub thread_id: String,
    /// The item with the image.
    #[ts(type = "number")]
    pub ordinal: u64,
    /// The image's place in the item's `content`.
    pub index: u32,
    /// As in `workspace.readFile`.
    pub edge: Option<u32>,
}

/// Find within one thread, including history the client has not loaded.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadFindParams {
    pub thread_id: String,
    /// Literal, case-insensitive text. Only user and agent messages are searched.
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadFindMatch {
    pub item_id: String,
    #[ts(type = "number")]
    pub ordinal: u64,
    /// Non-overlapping occurrences in the message text.
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadFindResult {
    /// Oldest first.
    pub matches: Vec<ThreadFindMatch>,
}

/// Create a native session and send the first message. `content` goes to the agent unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadStartParams {
    pub agent_id: String,
    pub cwd: String,
    pub content: Vec<ContentBlock>,
    /// Option id to value, for options the user changed from the agent's defaults.
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recover_only: Option<bool>,
    // Explicitly start an independent child in the parent's project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadResult {
    pub thread: ThreadSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ThreadSendMode {
    Queue,
    Steer,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSendParams {
    pub thread_id: String,
    pub content: Vec<ContentBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mode: Option<ThreadSendMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recover_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadQueueCancelParams {
    pub thread_id: String,
    pub queue_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadSteerQueuedParams {
    pub thread_id: String,
    pub queue_id: String,
    pub stop_and_send: Option<bool>,
    pub incarnation: Option<String>,
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadForkParams {
    pub thread_id: String,
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadRollbackParams {
    pub thread_id: String,
    pub before_turn_id: String,
    pub last_seen_user_message_id: String,
    /// Goes on although the agent left processes running, which can end with its runtime. Without
    /// it such a request fails with `background_work`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSideQuestionParams {
    pub thread_id: String,
    pub question: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSideQuestionResult {
    pub answer: String,
}

/// The original question confirms cancellation separately from the control receipt.
pub const SIDE_INTERRUPTED: &str = "Side turn interrupted";

/// The side chat RPCs are for the native desktop connection. IDs increase on that connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideChatId {
    pub thread_id: String,
    pub chat_id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideChatParams {
    #[serde(flatten)]
    pub id: SideChatId,
    pub question: String,
    /// Optional for older clients. Controls require a positive, increasing ID per chat.
    #[serde(default)]
    pub question_id: u64,
    pub follow: bool,
    /// Reject a continuation whose connection-scoped handle has been lost.
    #[serde(default)]
    pub require_existing: bool,
    #[serde(default)]
    pub inference: SideChatOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideChatControlParams {
    #[serde(flatten)]
    pub id: SideChatId,
    pub question_id: u64,
    #[serde(flatten)]
    pub action: SideChatAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum SideChatAction {
    Steer { text: String },
    Interrupt,
}

/// Turn-local choices in the desktop side pane. An absent choice follows the parent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SideChatOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
}

impl SideChatOptions {
    pub fn inherits(&self) -> bool {
        self.effort.is_none() && self.service_tier.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadRewindFilesParams {
    pub thread_id: String,
    pub user_message_id: String,
    #[serde(default)]
    pub dry_run: bool,
    /// The client displays skipped-link warnings itself.
    pub displays_skipped_links: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RewindFilesResult {
    pub can_rewind: bool,
    pub dry_run: bool,
    pub error: Option<String>,
    pub files_changed: Vec<String>,
    #[ts(type = "number | null")]
    pub insertions: Option<u64>,
    #[ts(type = "number | null")]
    pub deletions: Option<u64>,
    /// How many files the agent left alone because a link made restoring them unsafe.
    /// Only a real rewind reports it; a preview always says 0.
    #[ts(type = "number | string[]")]
    pub skipped_links: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSetOptionParams {
    pub thread_id: String,
    pub option_id: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OptionsResult {
    pub options: Vec<ConfigOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadRespondParams {
    pub thread_id: String,
    pub request_id: String,
    pub resolution: RequestResolution,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayPendingAction {
    pub action_id: String,
    pub request_id: String,
    pub request: crate::InteractionRequest,
    pub uncertain: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct RelayActions {
    pub incarnation: Option<String>,
    pub turn_id: Option<String>,
    pub pending_actions: Vec<RelayPendingAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayThreadOpenResult {
    #[serde(flatten)]
    pub snapshot: ThreadOpenResult,
    #[serde(flatten)]
    pub actions: RelayActions,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayRespondParams {
    #[serde(flatten)]
    pub response: ThreadRespondParams,
    pub incarnation: String,
    pub action_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayInterruptParams {
    pub thread_id: String,
    pub incarnation: String,
    pub turn_id: String,
}

/// Arco-local metadata only; never written into the agent's own store.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadUpdateParams {
    pub thread_id: String,
    pub title: Option<String>,
    pub archived: Option<bool>,
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSetDeletedParams {
    pub thread_id: String,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub purge: Option<bool>,
    /// For `purge`, as in `threads.rollback`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadAcknowledgeFailureParams {
    pub thread_id: String,
    pub failure_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadRawParams {
    pub thread_id: String,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ThreadRawResult {
    /// Oldest first. Empty for history that was never attached in Arco.
    pub entries: Vec<RawEntry>,
    pub cursor: Option<String>,
    pub append: Option<bool>,
    pub prefix_len: Option<u32>,
    pub retained: Option<u32>,
}
