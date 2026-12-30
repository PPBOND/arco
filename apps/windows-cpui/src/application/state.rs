use super::*;

pub(crate) struct StartOrigin {
    pub generation: u64,
    pub project: String,
    pub receipt: String,
}

#[derive(Default)]
pub(crate) struct Composer {
    pub starting: Option<FirstMessage>,
    /// The request can name a new worktree, and a recovery query can run in another pane.
    pub starts: HashMap<String, StartOrigin>,
    /// Keep a rejected send readable after its toast disappears, only in the originating view.
    pub send_failure: Option<(u64, String, String)>,
    pub stopping: Option<StopRequest>,
    pub request_focus: bool,
    pub focused: bool,
    pub reply_open: bool,
    pub reply_shown: bool,
    pub reply_anchor: cpui::Rect,
    pub reply_bounds: Option<cpui::Rect>,
    pub attachments: crate::drafts::Attachments,
    pub reviews: HashMap<String, Vec<crate::review::Draft>>,
    /// Unconfirmed receipts only. In flight, Pending::Sent owns this draft.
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
    pub drafts: crate::drafts::State,
    pub mentioned: HashMap<String, std::collections::BTreeSet<String>>,
    pub mentions: Vec<MentionTarget>,
    pub question_drafts: HashMap<(String, String), AnswerDraft>,
    /// Messages being sent, by conversation, until the agent's copy arrives or the send settles.
    pub outgoing: HashMap<String, Outgoing>,
}

/// A new thread has no ID until the start reply. Keep only its bounded preview in this pane.
pub(crate) struct FirstMessage {
    pub generation: u64,
    pub preview: String,
    pub attachments: usize,
}

pub(crate) struct StopRequest {
    pub generation: u64,
    pub after: Option<u64>,
    pub request: u64,
    pub started: std::time::Instant,
}

/// What a send shows at the end of its conversation before the agent's copy of it arrives.
/// The pending request retains the original text for recovery.
pub(crate) struct Outgoing {
    pub params: std::sync::Arc<Value>,
    /// Whether the conversation's agent leaves file blocks out of its copy, as Codex does
    /// for every file, typed as `@path` or attached.
    pub drops_files: bool,
    /// The start of the text, about as tall as the agent's copy folds it.
    pub preview: String,
    /// Images and files sent with it.
    pub attachments: usize,
    /// The newest timeline ordinal when it was sent. The agent's copy comes after it.
    pub after: Option<u64>,
}

pub(super) fn same_block(sent: &Value, block: &ContentBlock, echo: bool) -> bool {
    match block {
        ContentBlock::Text { text } => sent["type"] == "text" && sent["text"] == text.as_str(),
        ContentBlock::Image {
            mime_type,
            data,
            uri,
        } => {
            sent["type"] == "image"
                && sent["mimeType"] == mime_type.as_str()
                && sent["data"].as_str() == data.as_deref()
                && sent["uri"].as_str() == uri.as_deref()
        }
        ContentBlock::File { path, name } => {
            sent["type"] == "file"
                && sent["path"] == path.as_str()
                && (echo || sent["name"].as_str() == name.as_deref())
        }
    }
}

impl Outgoing {
    /// Whether `content` repeats this message block for block in order, comparing files by
    /// path. With `drops_files`, file blocks are skipped on both sides. A different image
    /// payload stops the comparison at its length or first differing byte; only the real
    /// copy is read through, once, because it removes the message.
    pub fn carried_by(&self, content: &[ContentBlock], drops_files: bool) -> bool {
        let kept =
            |block: &&ContentBlock| !drops_files || !matches!(block, ContentBlock::File { .. });
        let mut sent = self.params["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| !drops_files || part["type"] != "file");
        let mut copy = content.iter().filter(kept);
        loop {
            match (sent.next(), copy.next()) {
                (None, None) => return true,
                (Some(sent), Some(copy)) if same_block(sent, copy, true) => {}
                _ => return false,
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Continuity {
    pub(crate) logical: crate::continuity::Routes,
    pub(crate) past: crate::continuity::Past,
    pub(crate) inactive_route: Option<(String, String)>,
    pub(crate) policy_fields: [String; 2],
    pub(crate) usage: Option<(String, Value)>,
    pub(crate) recovered_blocks: HashMap<String, Vec<ContentBlock>>,
    pub(crate) recovered_context: HashMap<String, String>,
    pub(crate) switch_menu: crate::chat::SwitchMenu,
    pub(crate) routes: HashMap<String, crate::completions::Selection>,
}

#[derive(Default)]
pub(crate) struct MessageFinder {
    pub query: String,
    pub(crate) results: FindResults,
    pub open: bool,
}

#[derive(Default)]
pub(crate) struct Host {
    pub remote: Value,
    pub pairing: Value,
    /// Whether Arco starts at sign-in, asked of the host when General is next drawn after the
    /// window shows or Settings opens. A host without a desktop has nothing to say.
    pub autostart: Option<Option<bool>>,
    pub voice: Value,
    /// How far the download of a speech model is, or why the last one failed.
    #[cfg(windows)]
    pub voice_progress: Value,
    /// The state of the models changed while it was being read.
    #[cfg(windows)]
    pub voice_again: bool,
    pub badge: u32,
    pub applied_badge: Option<u32>,
    pub language: Option<&'static str>,
    pub notifications: Vec<arco_proto::rpc::NotifyParams>,
    pub visible: bool,
    pub app_info: Option<arco_proto::rpc::AppInfo>,
}

#[derive(Default)]
pub(crate) struct Updates {
    pub status: Value,
    pub notes: crate::document::DeferredMarkdown,
    #[cfg(windows)]
    pub due: Option<std::time::Instant>,
    #[cfg(windows)]
    pub timer: Option<tokio::task::JoinHandle<()>>,
    pub checking: bool,
    pub failures: u8,
    pub auto_request: Option<u64>,
    #[cfg(windows)]
    pub installer: Option<crate::native_updater::Installer>,
}

impl Updates {
    pub(super) fn begin_check(&mut self) {
        self.checking = true;
        #[cfg(windows)]
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }

    pub(super) fn finish_check(&mut self, success: bool) {
        self.checking = false;
        self.failures = if success {
            0
        } else {
            self.failures.saturating_add(1)
        };
        #[cfg(windows)]
        {
            let seconds = match self.failures {
                0 => 6 * 60 * 60,
                1 => 60,
                2 => 5 * 60,
                _ => 30 * 60,
            };
            self.due = Some(std::time::Instant::now() + std::time::Duration::from_secs(seconds));
        }
    }
}

#[derive(Default)]
pub(crate) struct ToolViews {
    pub raw: crate::tool_log::Raw,
    pub raw_open: bool,
    pub loads: HashMap<String, ToolLoad>,
    pub disclosures: HashMap<String, crate::work_log::Disclosure>,
}

#[derive(Default)]
pub(crate) struct Catalogue {
    /// Running turns survive pane changes and eviction of their history.
    pub turn_clocks: HashMap<String, crate::conversation_header::TurnClock>,
    /// The child sessions that Arco runs, by the ID of the conversation that has them.
    pub delegated: HashMap<String, Vec<String>>,
    pub projects: Vec<Project>,
    pub(crate) project_index: std::sync::OnceLock<HashMap<String, usize>>,
    pub ids: HashMap<String, usize>,
    pub cursor: Option<String>,
    pub root_filter: Option<serde_json::Value>,
    pub depth: usize,
    pub refresh: Option<crate::catalogue::Refresh>,
    pub loaded: bool,
    pub again: bool,
    pub clock: u64,
    pub started: u64,
    pub changes: HashMap<String, u64>,
    pub pages: HashMap<crate::catalogue::Scope, crate::catalogue::Page>,
    pub history_added: Option<usize>,
    pub project_filter: Option<serde_json::Value>,
    pub project_queue: std::collections::VecDeque<crate::catalogue::Scope>,
}

pub(crate) struct Sidebar {
    /// Pending until the destination appears in the virtual list.
    pub reveal: Option<String>,
    pub expanded: HashSet<String>,
    pub children_open: HashSet<String>,
    pub dirty: bool,
    pub selected: String,
    pub peers: HashSet<usize>,
    pub expires: Option<i64>,
    pub rows: Vec<crate::sidebar::Row>,
    /// For each row, the levels of child sessions that go on below it.
    pub branches: Vec<u8>,
    pub busy_children: HashMap<String, Vec<String>>,
    /// The part of each conversation that stood above the projects because it needs the user.
    pub lifted: HashMap<String, u8>,
    pub places: crate::sidebar::Places,
    pub marks: crate::sidebar::Marks,
}
impl Default for Sidebar {
    fn default() -> Self {
        Self {
            reveal: None,
            expanded: HashSet::new(),
            children_open: HashSet::new(),
            dirty: true,
            selected: String::new(),
            peers: HashSet::new(),
            expires: None,
            rows: Vec::new(),
            branches: Vec::new(),
            busy_children: HashMap::new(),
            lifted: HashMap::new(),
            places: Default::default(),
            marks: Default::default(),
        }
    }
}

#[derive(Default)]
pub(crate) struct WorktreeState {
    pub cache: crate::worktree_cache::Worktrees,
    pub pending: HashMap<String, u64>,
    pub queue: std::collections::VecDeque<String>,
    pub project_picker: crate::chat::project_picker::State,
    pub draft: crate::chat::new_worktree::State,
}

#[derive(Default)]
pub(crate) struct Dialogs {
    pub changes: Option<crate::turn_changes::Dialog>,
    pub confirm: Option<(&'static str, Value, String)>,
    pub confirm_shown: Option<(&'static str, Value, String)>,
    pub recovery_shown: bool,
    pub fields: HashMap<String, String>,
    pub fonts_key: Option<(String, String, String)>,
    #[cfg(windows)]
    pub font_picker: crate::font_picker::FontPicker,
}

pub(crate) struct ThemeEditor {
    pub editing: Option<Value>,
    pub variant: String,
    pub preview: Option<Value>,
}
impl Default for ThemeEditor {
    fn default() -> Self {
        Self {
            editing: None,
            variant: "light".into(),
            preview: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn update_rechecks_back_off_and_do_not_revive_completed_progress() {
        let mut app = Conversation::default();
        for delay in [60, 300, 1800, 1800] {
            app.fetch("app.checkUpdate", json!({}), "update");
            let request = app.product.next;
            app.product.updates.auto_request = Some(request);
            let before = std::time::Instant::now();
            app.reject_reply(request, "network".into(), "offline".into());
            let updates = &app.product.updates;
            assert!(!updates.checking && updates.auto_request.is_none());
            assert_eq!(updates.due.unwrap().duration_since(before).as_secs(), delay);
        }
        let found = json!({"available":true, "latestVersion":"1.2.0","canAutoInstall":true});
        app.product.updates.status = json!({"progress":{"done":true,"error":"old error"}});
        app.fetch("app.checkUpdate", json!({}), "update");
        app.receive_reply(app.product.next, found.clone());
        assert_eq!(app.product.updates.failures, 0);
        assert_eq!(app.product.updates.status, found);
        let active = json!({"done":false, "stage":"downloading","downloadedBytes":123});
        app.product.updates.status["progress"] = active.clone();
        app.fetch("app.checkUpdate", json!({}), "update");
        app.receive_reply(app.product.next, found);
        assert_eq!(app.product.updates.status["progress"], active);
    }
    #[test]
    fn initial_window_has_editable_preferences_and_rebuilds_its_sidebar() {
        let product = Product::default();
        assert_eq!(product.prefs, json!({}));
        assert_eq!(product.settings, json!({}));
        assert_eq!(product.theme.variant, "light");
        assert!(product.sidebar.dirty);
        assert!(product.sidebar.rows.is_empty());
        assert!(product.updates.auto_request.is_none());
    }
    #[test]
    fn late_catalogue_failure_keeps_a_new_page_request_pending() {
        let mut app = Conversation::default();
        let scope = crate::catalogue::Scope::Children("parent".into());
        app.product.catalogue.pages.insert(
            scope.clone(),
            crate::catalogue::Page {
                status: crate::catalogue::PageStatus::Loading(2),
                ..Default::default()
            },
        );
        app.product.pending.insert(
            1,
            Pending::Catalogue(CatalogueRequest::Page {
                scope: scope.clone(),
                revision: 1,
                started: 0,
            }),
        );
        app.reject_reply(1, "stale".into(), "old page".into());
        assert!(app.product.catalogue.pages[&scope].pending());
        assert!(!app.product.pending.contains_key(&1));
    }
}
