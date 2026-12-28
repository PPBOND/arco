//! The part of [`Product`] that belongs to one open conversation.
use super::*;

/// The newest request for each kind of data. A reply to an older one is dropped.
#[derive(Default)]
pub struct Revisions {
    window: HashMap<&'static str, u64>,
    /// Those of the open conversation. Each pane of a split window asks for its own.
    pane: HashMap<&'static str, u64>,
}

impl Revisions {
    fn of(&self, key: &str) -> &HashMap<&'static str, u64> {
        if Self::by_pane(key) {
            &self.pane
        } else {
            &self.window
        }
    }

    fn by_pane(key: &str) -> bool {
        matches!(key, "options" | "mentions" | "find" | "search-item" | "raw")
            || key.starts_with("workspace:")
    }

    pub fn get(&self, key: &str) -> Option<&u64> {
        self.of(key).get(key)
    }

    pub fn entry(
        &mut self,
        key: &'static str,
    ) -> std::collections::hash_map::Entry<'_, &'static str, u64> {
        let kept = if Self::by_pane(key) {
            &mut self.pane
        } else {
            &mut self.window
        };
        kept.entry(key)
    }

    pub fn insert(&mut self, key: &'static str, revision: u64) {
        *self.entry(key).or_default() = revision;
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Revisions {
    type Output = u64;
    fn index(&self, key: &str) -> &u64 {
        &self.of(key)[key]
    }
}

macro_rules! pane {
    ($($field:ident: $type:ty = $($at:ident).+,)+) => {
        /// What [`Product`] holds of one conversation, while another one has its place there.
        #[derive(Default)]
        pub(crate) struct Pane {
            $(pub(crate) $field: $type,)+
            pub(crate) side_chat: crate::side_questions::Shown,
        }

        impl Product {
            /// Exchanges the open conversation for the one in `pane`.
            pub(crate) fn exchange(&mut self, pane: &mut Pane) {
                $(std::mem::swap(&mut self.$($at).+, &mut pane.$field);)+
                self.side_questions.exchange(&mut pane.side_chat);
            }
        }
    };
}

pane! {
    thread: Option<ThreadSummary> = thread,
    options: Vec<ConfigOption> = options,
    option_read: Option<Box<preload::OptionRead>> = option_read,
    options_snapshot_revision: u64 = options_snapshot_revision,
    model_catalog: crate::chat::ModelCatalog = model_catalog,
    commands: Vec<SlashCommand> = commands,
    queue: Vec<QueuedMessage> = queue,
    usage: ThreadUsage = usage,
    tools: state::ToolViews = tools,
    finder: state::MessageFinder = finder,
    history_edit: crate::history_actions::Edit = history_edit,
    usage_view: crate::completions::UsageView = usage_view,
    completions: crate::completions::State = completions,
    revisions: HashMap<&'static str, u64> = revisions.pane,
    // The page of a new conversation.
    agent: String = agent,
    cwd: String = cwd,
    new_options: crate::options::Draft = new_options,
    new_thread_open: bool = new_thread_open,
    new_draft_key: String = new_draft_key,
    ordinary_agent: Option<String> = ordinary_agent,
    project_picker: crate::chat::project_picker::State = worktrees.project_picker,
    worktree: crate::chat::new_worktree::State = worktrees.draft,
    // The composer. What it holds of a conversation is kept by the ID of that conversation.
    send_failure: Option<(u64, String, String)> = composer.send_failure,
    starting: Option<state::FirstMessage> = composer.starting,
    stopping: Option<StopRequest> = composer.stopping,
    request_focus: bool = composer.request_focus,
    focused: bool = composer.focused,
    reply_open: bool = composer.reply_open,
    reply_shown: bool = composer.reply_shown,
    reply_anchor: cpui::Rect = composer.reply_anchor,
    reply_bounds: Option<cpui::Rect> = composer.reply_bounds,
    selection_actions: crate::replies::Selection = composer.selection_actions,
    mentions: Vec<MentionTarget> = composer.mentions,
    // Earlier sessions of the same conversation with other agents.
    past: crate::continuity::Past = continuity.past,
    inactive_route: Option<(String, String)> = continuity.inactive_route,
    policy_fields: [String; 2] = continuity.policy_fields,
    totals: Option<(String, Value)> = continuity.usage,
    switch_menu: crate::chat::SwitchMenu = continuity.switch_menu,
}
