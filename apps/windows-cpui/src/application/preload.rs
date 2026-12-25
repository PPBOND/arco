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
    menu_read: Option<(u64, String, Instant, arco_proto::ConfigOption)>,
    cwd: String,
    since: Option<Instant>,
    done: Option<(u64, String)>,
    defaults: BTreeMap<String, AgentOptionsResult>,
    attempted: Vec<(String, Option<String>)>,
}

pub struct Request {
    since: Instant,
    agent: String,
    model: Option<String>,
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

    #[test]
    fn menu_refresh_merges_choices_without_resetting_live_settings() {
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
        let mut stored: AgentOptionsResult = serde_json::from_value(options("opus")).unwrap();
        stored.options[0].current_value = "legacy".into();
        stored.options[0].choices[0].value = "legacy".into();
        app.product.options = stored.options;
        app.rpc(
            "agents.options",
            json!({"agentId":app.product.thread.as_ref().unwrap().agent_id,
                "cwd":app.product.cwd,"prepare":false}),
            Pending::Suggestions(SuggestionsRequest::Preload(Request {
                since: app.product.preload.since.unwrap(),
                agent: app.product.thread.as_ref().unwrap().agent_id.clone(),
                model: None,
            })),
        );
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
            || !self
                .product
                .usable_agents()
                .any(|a| a.id == *agent && can_preload(a))
            || self
                .product
                .preload
                .menu_read
                .as_ref()
                .is_some_and(|(generation, id, at, _)| {
                    *generation == self.generation && id == agent && at.elapsed() < MODEL_LIST_TTL
                })
            || self.product.pending.values().any(|p| match p {
                Pending::Data("options", generation, _) => *generation == self.generation,
                Pending::Suggestions(SuggestionsRequest::MenuModels(generation, id)) => {
                    *generation == self.generation && id == agent
                }
                _ => false,
            })
        {
            return;
        }
        self.rpc(
            "agents.options",
            json!({"agentId":agent, "cwd":cwd, "prepare":true}),
            Pending::Suggestions(SuggestionsRequest::MenuModels(
                self.generation,
                agent.clone(),
            )),
        );
    }

    pub(super) fn apply_menu_models(&mut self, generation: u64, agent: String, value: Value) {
        let Some(thread) = &self.product.thread else {
            return;
        };
        if generation != self.generation || thread.id != self.selected || thread.agent_id != agent {
            return;
        }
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
        if thread.cwd.as_deref() == Some(self.product.preload.cwd.as_str()) {
            // A menu read uses prepare=true. Supersede the older speculative default,
            // including its pending reply, so a later new chat sees the refreshed list.
            self.product.pending.retain(|_, pending| !matches!(pending,
                Pending::Suggestions(SuggestionsRequest::Preload(req))
                    if req.agent == agent && req.model.is_none() && Some(req.since) == self.product.preload.since));
            if result.needs_session {
                self.product.preload.defaults.remove(&agent);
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
            self.product.preload.menu_read =
                Some((generation, agent, Instant::now(), fresh.clone()));
            if !merge_model_choices(current, &fresh) {
                return;
            }
        } else {
            fresh.current_value = thread.model.clone().unwrap_or_default();
            self.product.preload.menu_read =
                Some((generation, agent, Instant::now(), fresh.clone()));
            self.product.options.push(fresh);
        }
        self.product.model_catalog = Default::default();
        self.invalidate_completions();
    }

    pub(crate) fn replace_session_options(&mut self, mut options: Vec<arco_proto::ConfigOption>) {
        if let Some((generation, agent, at, catalogue)) = &self.product.preload.menu_read
            && *generation == self.generation
            && at.elapsed() < MODEL_LIST_TTL
            && self
                .product
                .thread
                .as_ref()
                .is_some_and(|t| t.id == self.selected && t.agent_id == *agent)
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
                        SuggestionsRequest::Preload(_)
                            | SuggestionsRequest::PrepareSwitch(_)
                            | SuggestionsRequest::MenuModels(..)
                    )
            )
        }) {
            return;
        }
        let warm = &product.preload;
        // Only use sessionless probes here. Never prepare individual Dario models.
        let mut eligible = product
            .usable_agents()
            .filter(|a| can_preload(a) || (a.id == "dario" && a.auth.state == AuthState::Ok))
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>();
        eligible.sort_by_key(|id| match *id {
            "dario" => 0,
            "codex" => 2,
            _ => 1,
        });
        let default = eligible.iter().copied().find(|id| {
            (!self.selected.is_empty() || product.agent != *id)
                && !warm
                    .attempted
                    .iter()
                    .any(|(agent, m)| agent == id && m.is_none())
        });
        let (agent, model) = if let Some(id) = default {
            (id.to_owned(), None)
        } else {
            if self.selected.is_empty() && product.new_options.loading() {
                return;
            }
            let choice = product
                .options
                .iter()
                .find(|o| o.category == ConfigCategory::Model && o.id == "model")
                .filter(|_| {
                    self.selected.is_empty()
                        && product.agent != "dario"
                        && eligible.contains(&product.agent.as_str())
                })
                .and_then(|models| {
                    models.choices.iter().take(8).find(|c| {
                        !c.danger
                            && !c.value.is_empty()
                            && c.value != models.current_value
                            && !warm.attempted.iter().any(|(agent, m)| {
                                agent == &product.agent && m.as_ref() == Some(&c.value)
                            })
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
        self.rpc(
            "agents.options",
            params,
            Pending::Suggestions(SuggestionsRequest::Preload(Request {
                since,
                agent,
                model,
            })),
        );
    }

    pub(super) fn receive_preload(&mut self, req: Request, value: Value) {
        if self.product.preload.since != Some(req.since) {
            return;
        }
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
            if self.selected.is_empty()
                && self.product.agent == req.agent
                && self.product.cwd == self.product.preload.cwd
                && model == models.current_value
            {
                self.product.new_options.store_model(&result);
            }
        } else {
            self.product.preload.defaults.insert(req.agent, result);
        }
    }

    pub(super) fn use_preload(
        &mut self,
        agent: &str,
        cwd: &str,
        selected: &BTreeMap<String, String>,
    ) -> bool {
        let warm = &self.product.preload;
        if warm.cwd != cwd || selected.keys().any(|id| id != "model") {
            return false;
        }
        if selected.is_empty()
            && warm.since.is_some_and(|at| at.elapsed().as_secs() < 60)
            && let Some(result) = warm.defaults.get(agent).cloned()
        {
            *self.product.revisions.entry("options").or_default() += 1;
            self.product.new_options.cache_model(&result);
            self.install_options(result);
            return true;
        }
        if let Some(id) = self.preload_request(agent, cwd, selected.get("model")) {
            let revision = self.product.revisions.entry("options").or_default();
            *revision += 1;
            self.product
                .pending
                .insert(id, Pending::Data("options", self.generation, *revision));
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
        self.product
            .pending
            .iter()
            .find_map(|(&id, pending)| match pending {
                Pending::Suggestions(SuggestionsRequest::Preload(req))
                    if Some(req.since) == warm.since
                        && warm.cwd == cwd
                        && req.agent == agent
                        && req.model.as_ref() == model =>
                {
                    Some(id)
                }
                _ => None,
            })
    }
}
