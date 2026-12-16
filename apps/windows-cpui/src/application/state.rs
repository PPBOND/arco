use super::*;

#[derive(Default)]
pub(crate) struct Composer {
    pub request_focus: bool,
    pub focused: bool,
    pub reply_open: bool,
    pub reply_shown: bool,
    pub reply_anchor: cpui::Rect,
    pub reply_bounds: Option<cpui::Rect>,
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
    pub drafts: crate::drafts::State,
    pub mentioned: HashMap<String, std::collections::BTreeSet<String>>,
    pub mentions: Vec<MentionTarget>,
    pub question_drafts: HashMap<(String, String), AnswerDraft>,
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
    /// Whether Arco starts at sign-in, read from the system when General is next drawn after
    /// the window shows or Settings opens.
    pub autostart: Option<bool>,
    pub voice: Value,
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
    pub due: Option<std::time::Instant>,
    pub checked: bool,
    pub auto_request: Option<u64>,
    #[cfg(windows)]
    pub installer: Option<crate::native_updater::Installer>,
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
    pub projects: Vec<Project>,
    pub(crate) project_index: std::sync::OnceLock<HashMap<String, usize>>,
    pub ids: HashMap<String, usize>,
    pub cursor: Option<String>,
    pub loaded: bool,
    pub again: bool,
    pub clock: u64,
    pub started: u64,
    pub changes: HashMap<String, u64>,
    pub pages: HashMap<crate::catalogue::Scope, crate::catalogue::Page>,
}

pub(crate) struct Sidebar {
    pub expanded: HashSet<String>,
    pub children_open: HashSet<String>,
    pub dirty: bool,
    pub selected: String,
    pub peers: HashSet<usize>,
    pub expires: Option<i64>,
    pub rows: Vec<crate::sidebar::Row>,
}
impl Default for Sidebar {
    fn default() -> Self {
        Self {
            expanded: HashSet::new(),
            children_open: HashSet::new(),
            dirty: true,
            selected: String::new(),
            peers: HashSet::new(),
            expires: None,
            rows: Vec::new(),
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
    pub confirm: Option<(&'static str, Value, String)>,
    pub confirm_shown: Option<(&'static str, Value, String)>,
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

#[derive(Default)]
pub(crate) struct Authentication {
    pub result: Option<arco_proto::rpc::AuthenticateResult>,
    pub agent: Option<String>,
    pub request: Option<u64>,
    pub shown: bool,
    pub focused: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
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
                pending: true,
                revision: 2,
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
        assert!(app.product.catalogue.pages[&scope].pending);
        assert!(!app.product.pending.contains_key(&1));
    }
}
