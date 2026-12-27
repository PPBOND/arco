use super::{BTreeMap, Conversation, Pending, SuggestionsRequest, Ui, Value, json};
use arco_proto::{AuthState, ConfigCategory, rpc::AgentOptionsResult};
use std::time::{Duration, Instant};

const SETTLE: Duration = Duration::from_millis(600);
const MODEL_LIST_TTL: Duration = Duration::from_secs(60);

fn can_preload(agent: &arco_proto::AgentInfo) -> bool {
    matches!(
        arco_proto::harness_of(&agent.id),
        "claude" | "antigravity" | "codex"
    ) && agent.auth.state != AuthState::Required
}

fn merge_model_choices(
    current: &mut arco_proto::ConfigOption,
    catalogue: &arco_proto::ConfigOption,
) -> bool {
    if current.choices == catalogue.choices {
        return false;
    }
    let mut choices = catalogue.choices.clone();
    if !choices
        .iter()
        .any(|choice| choice.value == current.current_value)
        && let Some(kept) = current
            .choices
            .iter()
            .find(|choice| choice.value == current.current_value)
    {
        choices.push(kept.clone());
    }
    if current.choices == choices {
        return false;
    }
    current.choices = choices;
    true
}

#[derive(Default)]
pub(crate) struct Preload {
    menu_read: Option<(MenuRead, Instant, arco_proto::ConfigOption)>,
    pub(super) cwd: String,
    since: Option<Instant>,
    done: Option<(u64, String)>,
    defaults: BTreeMap<String, AgentOptionsResult>,
    attempted: Vec<(String, Option<String>)>,
    // Only one speculative read at a time, shared by the window.
    pending: Option<u64>,
}

pub struct Request {
    since: Instant,
    agent: String,
    model: Option<String>,
    generation: u64,
}

/// Only the latest options read can still update this pane. Keep its key out of unrelated RPCs.
pub(crate) struct OptionRead {
    pub(super) id: u64,
    pub(super) owner: String,
    pub(super) agent: String,
    pub(super) cwd: String,
    pub(super) selected: BTreeMap<String, String>,
    pub(super) prepare: bool,
}

impl OptionRead {
    fn current(&self, app: &Conversation) -> bool {
        let product = &app.product;
        let thread = product.thread.as_ref();
        self.owner == app.draft_owner()
            && thread.is_none_or(|t| {
                t.id == app.selected
                    && self
                        .selected
                        .get("model")
                        .is_none_or(|model| t.model.as_ref() == Some(model))
            })
            && self.agent == thread.map_or(&product.agent, |t| &t.agent_id).as_str()
            && self.cwd
                == thread
                    .and_then(|t| t.cwd.as_ref())
                    .unwrap_or(&product.cwd)
                    .as_str()
    }
}

pub struct MenuRead {
    generation: u64,
    owner: String,
    agent: String,
    cwd: String,
    selected: bool,
    // A cancelled switch cannot reattach to the same request on retry.
    switch: bool,
}

impl MenuRead {
    fn current(&self, app: &Conversation) -> bool {
        self.generation == app.generation
            && self.owner == app.selected
            && app.product.thread.as_ref().is_some_and(|thread| {
                thread.id == self.owner
                    && thread.agent_id == self.agent
                    && thread.cwd.as_ref() == Some(&self.cwd)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Conversation {
        let mut app = Conversation::default();
        let product = &mut app.product;
        product.agent = "codex".into();
        product.cwd = "C:/fixture".into();
        product.preload.cwd.clone_from(&product.cwd);
        product.preload.since = Some(Instant::now());
        product.agents = ["custom", "antigravity", "claude", "codex"].into_iter().map(|id| {
            serde_json::from_value(json!({"id":id,"name":id,"kind":"acp","installed":true,
                "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":false,"resume":true,"listSessions":true}})).unwrap()
        }).collect();
        product.settings = json!({"agents":{"antigravity":{"enabled":false}}});
        app
    }

    fn options(model: &str) -> Value {
        json!({"options":[{"id":"model","category":"model","name":"Model","currentValue":model,
            "choices":[{"value":"opus","name":"Opus"},{"value":"fable","name":"Fable"}]}],"commands":[]})
    }

    fn session() -> Conversation {
        let mut app = fixture();
        let mut thread = crate::render_tests::conversation_fixture()
            .product
            .thread
            .take()
            .unwrap();
        thread.cwd = Some(app.product.cwd.clone());
        app.selected = thread.id.clone();
        app.product.thread = Some(thread);
        app.product.connected = true;
        app
    }

    #[test]
    fn duplicate_options_share_one_rpc_until_refusal_or_supersession() {
        use crate::backend::{Backend, Command};
        let mut app = fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        for prepare in [false, true] {
            app.load_options(prepare);
            let id = app.product.next;
            app.load_options(prepare);
            let Command::Rpc(sent, "agents.options", params) = commands.try_recv().unwrap() else {
                panic!("expected an options request");
            };
            assert_eq!(sent, id);
            assert_eq!(params["prepare"], prepare);
            assert!(commands.try_recv().is_err());
        }
        let latest = app.product.next;
        app.receive_reply(latest - 1, options("opus"));
        assert!(app.product.new_options.fetching());
        app.reject_reply(latest, "busy".into(), "retry".into());
        assert_eq!(app.product.new_options.failure(), Some("retry"));
        app.load_options(true);
        assert_ne!(latest, app.product.next);
        app.receive_reply(app.product.next, options("fable"));
        assert_eq!(app.product.options[0].current_value, "fable");
    }

    #[test]
    fn menu_and_switch_share_preparation_and_one_followup_catalogue() {
        use crate::backend::{Backend, Command};
        for native_first in [true, false] {
            let mut app = session();
            let (backend, mut commands) = Backend::recording();
            app.backend = Some(backend);
            if native_first {
                app.refresh_menu_models();
            }
            app.request_switch_targets(Some("codex".into()));
            app.refresh_menu_models();
            app.request_switch_targets(Some("codex".into()));
            let Command::Rpc(id, "agents.options", params) = commands.try_recv().unwrap() else {
                panic!("expected a prepared catalogue");
            };
            assert_eq!(params["prepare"], true);
            assert!(commands.try_recv().is_err());
            app.receive_reply(id, options("opus"));
            assert_eq!(app.product.options[0].choices.len(), 2);
            app.request_switch_targets(Some("codex".into()));
            app.request_switch_targets(None);
            let Command::Rpc(list, "conversations.targets", _) = commands.try_recv().unwrap()
            else {
                panic!("expected the refreshed targets");
            };
            assert!(commands.try_recv().is_err());
            app.receive_reply(list, json!([]));
            assert!(!app.product.continuity.switch_menu.loading);
            app.product.agents.retain(|agent| agent.id == "codex");
            app.preload_next(app.product.preload.since.unwrap());
            assert!(commands.try_recv().is_err());
        }
    }

    #[test]
    fn model_specific_preparation_never_reuses_native_defaults() {
        let mut app = session();
        app.refresh_menu_models();
        let native = app.product.next;
        let target = serde_json::from_value(json!({"agentId":"codex","optionId":"model",
            "model":"opus","label":"Opus","version":"v1"}))
        .unwrap();
        app.product.continuity.routes.insert(
            app.selected.clone(),
            crate::completions::Selection::new(target),
        );
        app.request_switch_targets(Some("codex".into()));
        let first = app.product.next;
        assert_ne!(first, native);
        app.request_switch_targets(Some("codex".into()));
        assert_eq!(first, app.product.next);
        app.product
            .continuity
            .routes
            .get_mut(&app.selected)
            .unwrap()
            .target
            .version = "v2".into();
        app.request_switch_targets(Some("codex".into()));
        let latest = app.product.next;
        assert_ne!(latest, first);
        app.receive_reply(first, options("opus"));
        assert_eq!(app.product.next, latest);
        app.receive_reply(latest, options("opus"));
        assert!(app.product.options.is_empty());
        assert!(app.product.next > latest);
    }

    #[test]
    fn a_superseded_preload_failure_stays_silent() {
        let mut app = session();
        app.product.agents.retain(|agent| agent.id == "codex");
        app.preload_next(app.product.preload.since.unwrap());
        let old = app.product.next;
        app.refresh_menu_models();
        app.receive_reply(app.product.next, options("opus"));
        app.reject_reply(old, "busy".into(), "late".into());
        assert!(app.status.is_empty());
        assert!(app.product.pending.is_empty());
    }

    #[test]
    fn cancelled_or_invalidated_menu_reads_cannot_complete_a_retry() {
        let mut app = session();
        app.request_switch_targets(Some("claude".into()));
        let cancelled = app.product.next;
        app.product.continuity.switch_menu.cancel_request();
        app.request_switch_targets(Some("claude".into()));
        let second = app.product.next;
        assert_ne!(cancelled, second);
        app.receive_reply(cancelled, options("opus"));
        assert_eq!(app.product.next, second);
        app.reject_reply(second, "busy".into(), "try again".into());
        assert_eq!(app.product.continuity.switch_menu.error, "try again");
        app.request_switch_targets(Some("claude".into()));
        let retry = app.product.next;
        assert_ne!(retry, second);
        app.product.thread.as_mut().unwrap().cwd = Some("C:/other".into());
        app.receive_reply(retry, options("opus"));
        assert_eq!(app.product.next, retry);
        assert!(!app.product.continuity.switch_menu.loading);
    }

    #[test]
    fn account_change_discards_both_old_choices_and_inflight_reads() {
        let mut app = session();
        app.refresh_menu_models();
        let old = app.product.next;
        let mut agent = app.product.agents.last().unwrap().clone();
        agent.auth.account = Some("other".into());
        app.server_event(arco_proto::rpc::ServerEvent::AgentChanged { agent });
        app.refresh_menu_models();
        let current = app.product.next;
        assert_ne!(current, old);
        app.receive_reply(old, options("opus"));
        assert!(app.product.options.is_empty());
        app.receive_reply(current, options("fable"));
        assert_eq!(
            app.product.preload.defaults["codex"].options[0].current_value,
            "fable"
        );
    }

    #[test]
    fn menu_refresh_merges_choices_without_resetting_live_settings() {
        let mut app = session();
        let mut stored: AgentOptionsResult = serde_json::from_value(options("opus")).unwrap();
        stored.options[0].current_value = "legacy".into();
        stored.options[0].choices[0].value = "legacy".into();
        app.product.options = stored.options;
        app.product.agents.retain(|agent| agent.id == "codex");
        app.preload_next(app.product.preload.since.unwrap());
        let preload = app.product.next;
        let old_live = app.product.options.clone();
        app.refresh_menu_models();
        let request = app.product.next;
        assert_ne!(request, preload);
        assert!(matches!(
            app.product.pending[&request],
            Pending::Suggestions(SuggestionsRequest::MenuModels(..))
        ));
        app.refresh_menu_models();
        assert_eq!(request, app.product.next);
        app.receive_reply(request, options("fable"));
        app.receive_reply(preload, options("opus"));
        let agent = &app.product.thread.as_ref().unwrap().agent_id;
        assert_eq!(
            app.product.preload.defaults[agent].options[0].current_value,
            "fable"
        );
        assert_eq!(app.product.options[0].current_value, "legacy");
        assert_eq!(app.product.options[0].choices.len(), 3);
        app.replace_session_options(old_live);
        assert_eq!(app.product.options[0].choices.len(), 3);
        assert_eq!(app.product.options[0].current_value, "legacy");
        app.refresh_menu_models();
        assert_eq!(request, app.product.next);
        app.generation += 1;
        app.refresh_menu_models();
        let stale = app.product.next;
        assert_ne!(request, stale);
        app.generation += 1;
        let saved = app.product.options.clone();
        let mut replacement = options("fable");
        replacement["options"][0]["choices"][0]["name"] = json!("Stale");
        app.receive_reply(stale, replacement);
        assert_eq!(app.product.options, saved);
    }

    #[test]
    fn switch_page_prepares_independently_and_discards_a_late_reply() {
        let mut app = session();
        let since = app.product.preload.since.unwrap();
        app.preload_next(since);
        let preload = app.preload_request("claude", "C:/fixture", None).unwrap();
        app.request_switch_targets(Some("claude".into()));
        let prepare = app.product.next;
        assert_ne!(preload, prepare);
        assert!(matches!(
            app.product.pending[&preload],
            Pending::Suggestions(SuggestionsRequest::Preload(_))
        ));
        app.receive_reply(preload, options("opus"));
        assert_eq!(app.product.next, prepare);
        assert!(app.product.continuity.switch_menu.loading);
        app.generation += 1;
        app.receive_reply(prepare, options("fable"));
        assert_eq!(app.product.next, prepare);
    }

    #[test]
    fn preloads_an_enabled_codex_profile_once() {
        let mut app = fixture();
        let mut profile = app.product.agents.pop().unwrap();
        profile.id = "codex-0123456789abcdef".into();
        profile.kind = arco_proto::AgentKind::Codex;
        app.product.agents = vec![profile];
        let since = app.product.preload.since.unwrap();
        app.preload_next(since);
        let id = app
            .preload_request("codex-0123456789abcdef", "C:/fixture", None)
            .unwrap();
        app.receive_reply(id, options("opus"));
        app.preload_next(since);
        assert_eq!(app.product.next, id);
    }

    #[test]
    fn cached_child_options_respect_confirmed_parent_access() {
        let mut app = fixture();
        let mut thread = crate::render_tests::conversation_fixture()
            .product
            .thread
            .take()
            .unwrap();
        thread.cwd = Some(app.product.cwd.clone());
        thread.live = true;
        app.selected = thread.id.clone();
        app.product.thread = Some(thread);
        app.snapshot_ready = true;
        let mut cached: AgentOptionsResult = serde_json::from_value(options("opus")).unwrap();
        let mut access: arco_proto::ConfigOption = serde_json::from_value(json!({
            "id":"permissions", "name":"Permissions", "category":"mode", "currentValue":"write",
            "choices":[{"name":"Read","value":"read-only"},{"name":"Write","value":"write"}]
        }))
        .unwrap();
        cached.options.push(access.clone());
        app.product.preload.defaults.insert("codex".into(), cached);
        access.current_value = "read-only".into();
        app.product.options.push(access);

        app.new_child(&app.selected.clone(), app.product.cwd.clone());
        assert!(!app.product.new_options.loading());
        assert_eq!(app.product.options[1].current_value, "read-only");
        let submitted = app.product.new_options.submitted(&app.product.options);
        assert_eq!(submitted["permissions"], "read-only");
    }

    #[test]
    fn a_split_composer_cannot_promote_another_panes_preload() {
        let mut app = fixture();
        app.selected = "codex:parent".into();
        app.product.agent = "claude".into();
        app.preload_next(app.product.preload.since.unwrap());
        let preload = app.preload_request("claude", "C:/fixture", None).unwrap();
        app.start_beside();
        let request = app.product.next;
        assert!(app.split.many());
        assert!(matches!(
            app.product.pending[&request],
            Pending::Data("options", ..)
        ));
        app.deliver(crate::backend::Update::Reply(preload, options("opus")));
        assert!(app.product.new_options.fetching());
        app.deliver(crate::backend::Update::Reply(request, options("fable")));
        assert!(!app.product.new_options.loading());
        assert_eq!(app.product.options[0].current_value, "fable");
    }

    #[test]
    fn preloads_once_and_promotes_an_inflight_pick() {
        let mut app = fixture();
        let since = app.product.preload.since.unwrap();
        app.preload_next(since);
        let id = app.preload_request("claude", "C:/fixture", None).unwrap();
        app.preload_next(since);
        assert_eq!(app.product.next, id);
        assert!(
            app.preload_request("claude", "C:/elsewhere", None)
                .is_none()
        );
        app.product.agent = "claude".into();
        app.load_options(false);
        app.load_options(false);
        assert_eq!(app.product.next, id);
        app.receive_reply(id, options("opus"));
        assert_eq!(app.product.options[0].current_value, "opus");
        app.product.settings["agents"]["codex"] = json!({"enabled":false});
        app.preload_next(since);
        let model = app.product.next;
        assert!(model > id);
        app.receive_reply(model, options("fable"));
        assert_eq!(app.product.options[0].current_value, "opus");
        app.change_option("model", "fable");
        assert!(!app.product.new_options.fetching());
        assert_eq!(app.product.options[0].current_value, "fable");
    }

    #[test]
    fn background_results_do_not_overwrite_the_active_composer() {
        let mut app = fixture();
        let since = app.product.preload.since.unwrap();
        app.preload_next(since);
        app.receive_reply(app.product.next, options("opus"));
        assert!(app.product.options.is_empty());
        let prior = app.product.next;
        app.product.agent = "claude".into();
        app.load_options(false);
        assert_eq!(app.product.next, prior);
        assert_eq!(app.product.options[0].current_value, "opus");
        app.preload_next(since);
        app.reject_reply(app.product.next, "busy".into(), "not available".into());
        assert!(app.status.is_empty());
        app.product.cwd = "C:/another".into();
        app.load_options(false);
        assert!(app.product.new_options.fetching());
    }
}

impl Conversation {
    pub(crate) fn invalidate_agent_options(&mut self, agents: &[&str]) {
        // A profile change must not restart speculation for every other account.
        let warm = &mut self.product.preload;
        warm.done = None;
        warm.defaults.retain(|id, _| !agents.contains(&id.as_str()));
        warm.attempted
            .retain(|(id, _)| !agents.contains(&id.as_str()));
        warm.menu_read
            .take_if(|(read, ..)| agents.contains(&read.agent.as_str()));
        if let Some(id) = warm.pending
            && matches!(self.product.pending.get(&id),
                Some(Pending::Suggestions(SuggestionsRequest::Preload(read)))
                if agents.contains(&read.agent.as_str()))
        {
            warm.pending = None;
        }
        self.each_pane(|view| {
            view.product.continuity.switch_menu.invalidate_models();
            view.draft_warmup
                .take_if(|last| agents.contains(&last.agent.as_str()));
            if view
                .product
                .option_read
                .as_ref()
                .is_some_and(|read| agents.contains(&read.agent.as_str()))
            {
                view.supersede_fetch("options");
            }
            if agents.contains(&view.product.agent.as_str()) {
                view.product.new_options = Default::default();
            }
        });
    }

    pub(crate) fn invalidate_model_lists(&mut self) {
        self.product.preload = Default::default();
        self.each_pane(|view| {
            view.product.continuity.switch_menu.invalidate_models();
        });
    }

    pub(crate) fn refresh_menu_models(&mut self) {
        let Some(thread) = self.product.thread.as_ref() else {
            return;
        };
        let Some(cwd) = thread.cwd.as_deref().filter(|s| !s.is_empty()) else {
            return;
        };
        let agent = &thread.agent_id;
        if !self.product.connected
            || thread.id != self.selected
            || self
                .product
                .preload
                .menu_read
                .as_ref()
                .is_some_and(|(read, at, _)| read.current(self) && at.elapsed() < MODEL_LIST_TTL)
            || self.pending_options().is_some()
            || !self
                .product
                .usable_agents()
                .any(|a| a.id == *agent && can_preload(a))
        {
            return;
        }
        self.request_menu_models(agent.clone(), cwd.to_owned(), false);
    }

    /// Both pickers may ask for the same prepared catalogue. A model-specific
    /// lookup must never supply the native defaults.
    pub(crate) fn request_menu_models(&mut self, agent: String, cwd: String, switching: bool) {
        let menu = &mut self.product.continuity.switch_menu;
        let target = self
            .product
            .continuity
            .routes
            .get(&self.selected)
            .map(|route| &route.target)
            .filter(|target| switching && target.agent_id == agent);
        if target.is_none() {
            for id in [menu.native_request, menu.request] {
                if id == 0 {
                    continue;
                }
                let Some(Pending::Suggestions(SuggestionsRequest::MenuModels(read))) =
                    self.product.pending.get_mut(&id)
                else {
                    continue;
                };
                if read.generation != self.generation
                    || read.owner != self.selected
                    || read.cwd != cwd
                    || read.agent != agent
                    || read.selected
                {
                    continue;
                }
                if switching {
                    if read.switch {
                        continue;
                    }
                    menu.request = id;
                    read.switch = true;
                } else if id == menu.native_request || menu.loading {
                    menu.native_request = id;
                } else {
                    continue;
                }
                return;
            }
        }
        if !switching {
            menu.native_request = self.product.next + 1;
        }
        let selected = target.map(|target| json!({(target.option_id.clone()):target.model}));
        let read = MenuRead {
            generation: self.generation,
            owner: self.selected.clone(),
            agent,
            cwd,
            selected: selected.is_some(),
            switch: switching,
        };
        self.rpc(
            "agents.options",
            json!({"agentId":read.agent, "cwd":read.cwd, "prepare":true,"selected":selected}),
            Pending::Suggestions(SuggestionsRequest::MenuModels(Box::new(read))),
        );
    }

    pub(super) fn apply_menu_models(&mut self, id: u64, read: MenuRead, value: Value) {
        if id != self.product.continuity.switch_menu.native_request || !read.current(self) {
            return;
        }
        self.product.continuity.switch_menu.native_request = 0;
        let agent = &read.agent;
        let Ok(result) = serde_json::from_value::<AgentOptionsResult>(value) else {
            return;
        };
        let Some(mut fresh) = result
            .options
            .iter()
            .find(|o| o.category == ConfigCategory::Model && !o.choices.is_empty())
            .cloned()
        else {
            return;
        };
        if read.cwd == self.product.preload.cwd {
            // Leave the old request tracked so its eventual refusal stays silent.
            if let Some(id) = self.product.preload.pending
                && matches!(self.product.pending.get(&id),
                    Some(Pending::Suggestions(SuggestionsRequest::Preload(req)))
                    if &req.agent == agent && req.model.is_none())
            {
                self.product.preload.pending = None;
            }
            if result.needs_session {
                self.product.preload.defaults.remove(agent);
            } else {
                self.product.preload.defaults.insert(agent.clone(), result);
            }
        }
        // A catalogue reply is authoritative for choices only, never for session settings.
        if let Some(current) = self
            .product
            .options
            .iter_mut()
            .find(|o| o.category == ConfigCategory::Model)
        {
            if current.id != fresh.id {
                return;
            }
            let changed = merge_model_choices(current, &fresh);
            self.product.preload.menu_read = Some((read, Instant::now(), fresh));
            if !changed {
                return;
            }
        } else {
            fresh.current_value = self
                .product
                .thread
                .as_ref()
                .and_then(|thread| thread.model.clone())
                .unwrap_or_default();
            self.product.preload.menu_read = Some((read, Instant::now(), fresh.clone()));
            self.product.options.push(fresh);
        }
        self.product.model_catalog = Default::default();
        self.invalidate_completions();
    }

    pub(crate) fn replace_session_options(&mut self, mut options: Vec<arco_proto::ConfigOption>) {
        if let Some((read, at, catalogue)) = &self.product.preload.menu_read
            && read.current(self)
            && at.elapsed() < MODEL_LIST_TTL
            && let Some(model) = options
                .iter_mut()
                .find(|o| o.category == ConfigCategory::Model && o.id == catalogue.id)
        {
            merge_model_choices(model, catalogue);
        }
        self.product.replace_options(options);
    }

    pub(crate) fn preload_models(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.guest.is_some() || self.remote_active() {
            return;
        }
        // What is read ahead is for one folder.
        if !self.has_focus() {
            return;
        }
        if self.core.strong_count() == 0
            || !self.product.connected
            || !self.product.settings_loaded
            || self.opening
            || self.wants_new_worktree()
            || self.product.pending_sends.contains(&self.selected)
        {
            return;
        }
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.as_deref())
            .unwrap_or(&self.product.cwd);
        let warm = &mut self.product.preload;
        if warm.cwd != cwd || warm.since.is_none() {
            *warm = Preload {
                cwd: cwd.into(),
                since: Some(Instant::now()),
                ..Default::default()
            };
        }
        if warm.done.as_ref().is_some_and(|(generation, agent)| {
            *generation == self.generation && agent == &self.product.agent
        }) {
            return;
        }
        let Some(since) = warm.since else { return };
        if since.elapsed() < SETTLE {
            ui.request_repaint_after(SETTLE.saturating_sub(since.elapsed()));
            return;
        }
        self.preload_next(since);
    }

    fn preload_next(&mut self, since: Instant) {
        let product = &self.product;
        if product.pending.values().any(|p| {
            matches!(
                p,
                Pending::Data("options", ..)
                    | Pending::Option(_)
                    | Pending::Suggestions(
                        SuggestionsRequest::Preload(_) | SuggestionsRequest::MenuModels(..)
                    )
            )
        }) {
            return;
        }
        let warm = &product.preload;
        // Only use sessionless probes here. Never prepare individual Dario models.
        let mut active_eligible = false;
        let default = product
            .usable_agents()
            .filter(|a| can_preload(a) || (a.id == "dario" && a.auth.state == AuthState::Ok))
            .map(|a| a.id.as_str())
            .filter(|id| {
                if self.selected.is_empty() && product.agent == *id {
                    active_eligible = true;
                    return false;
                }
                !warm.defaults.contains_key(*id)
                    && !warm
                        .attempted
                        .iter()
                        .any(|(agent, m)| agent == id && m.is_none())
            })
            .min_by_key(|id| match *id {
                "dario" => 0,
                "codex" => 2,
                _ => 1,
            })
            .map(str::to_owned);
        let (agent, model) = if let Some(id) = default {
            (id, None)
        } else {
            if self.selected.is_empty() && product.new_options.loading() {
                return;
            }
            let choice = product
                .options
                .iter()
                .find(|o| o.category == ConfigCategory::Model && o.id == "model")
                .filter(|_| active_eligible && product.agent != "dario")
                .and_then(|models| {
                    models.choices.iter().take(8).find(|c| {
                        !c.danger
                            && !c.value.is_empty()
                            && c.value != models.current_value
                            && !warm.attempted.iter().any(|(agent, m)| {
                                agent == &product.agent && m.as_ref() == Some(&c.value)
                            })
                            && !product.new_options.has_cached_model(&c.value)
                    })
                });
            let Some(choice) = choice else {
                self.product.preload.done = Some((self.generation, product.agent.clone()));
                return;
            };
            (product.agent.clone(), Some(choice.value.clone()))
        };
        let selected = model.as_ref().map(|value| json!({"model":value}));
        let params = json!({"agentId":agent,"cwd":warm.cwd,"selected":selected,"prepare":false});
        self.product
            .preload
            .attempted
            .push((agent.clone(), model.clone()));
        self.product.preload.pending = Some(self.product.next + 1);
        self.rpc(
            "agents.options",
            params,
            Pending::Suggestions(SuggestionsRequest::Preload(Request {
                since,
                agent,
                model,
                generation: self.generation,
            })),
        );
    }

    pub(super) fn receive_preload(&mut self, id: u64, req: Request, value: Value) {
        if self.product.preload.pending != Some(id) || self.product.preload.since != Some(req.since)
        {
            return;
        }
        self.product.preload.pending = None;
        let Ok(result) = serde_json::from_value::<AgentOptionsResult>(value) else {
            return;
        };
        if result.needs_session {
            return;
        }
        let Some(models) = result
            .options
            .iter()
            .find(|o| o.category == ConfigCategory::Model)
        else {
            return;
        };
        if let Some(model) = req.model {
            if req.generation == self.generation
                && self.selected.is_empty()
                && self.product.agent == req.agent
                && self.product.cwd == self.product.preload.cwd
                && model == models.current_value
            {
                self.product
                    .new_options
                    .store_model(std::borrow::Cow::Owned(result));
            }
        } else {
            self.product.preload.defaults.insert(req.agent, result);
        }
    }

    pub(crate) fn pending_options(&self) -> Option<&OptionRead> {
        let read = self.product.option_read.as_deref()?;
        match self.product.pending.get(&read.id)? {
            Pending::Data("options", generation, revision)
                if *generation == self.generation
                    && self.product.revisions.get("options") == Some(revision)
                    && read.current(self) =>
            {
                Some(read)
            }
            _ => None,
        }
    }

    pub(super) fn finish_option_read(&mut self, id: u64) -> bool {
        self.product
            .option_read
            .take_if(|read| read.id == id)
            .is_none_or(|read| read.current(self))
    }

    pub(super) fn use_preload(&mut self, agent: &str) -> bool {
        let warm = &self.product.preload;
        if warm.since.is_some_and(|at| at.elapsed() < MODEL_LIST_TTL)
            && let Some(result) = warm.defaults.get(agent).cloned()
        {
            *self.product.revisions.entry("options").or_default() += 1;
            self.product.new_options.cache_model(&result);
            self.install_options(result);
            return true;
        }
        false
    }

    // Promote a matching in-flight request, including foreground failure handling.
    pub(crate) fn preload_request(
        &self,
        agent: &str,
        cwd: &str,
        model: Option<&String>,
    ) -> Option<u64> {
        let warm = &self.product.preload;
        let id = warm.pending?;
        let Pending::Suggestions(SuggestionsRequest::Preload(req)) =
            self.product.pending.get(&id)?
        else {
            return None;
        };
        // Defaults belong to the folder. A specific model belongs to the draft that asked.
        (Some(req.since) == warm.since
            && (req.model.is_none() || req.generation == self.generation)
            && crate::split::pane_of(id) == crate::split::pane_of(self.generation)
            && warm.cwd == cwd
            && req.agent == agent
            && req.model.as_ref() == model)
            .then_some(id)
    }
}
