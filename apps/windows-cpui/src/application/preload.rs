use super::{BTreeMap, Conversation, Pending, SuggestionsRequest, Ui, Value, json};
use arco_proto::{AuthState, ConfigCategory, rpc::AgentOptionsResult};
use std::time::{Duration, Instant};

const SETTLE: Duration = Duration::from_millis(600);

#[derive(Default)]
pub(crate) struct Preload {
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
    pub(crate) fn preload_models(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.guest.is_some() || self.remote_active() {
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
                        SuggestionsRequest::Preload(_) | SuggestionsRequest::PrepareSwitch(_)
                    )
            )
        }) {
            return;
        }
        let warm = &product.preload;
        // Only these built-ins support automatic discovery. Other ACP agents may
        // install packages or leave persistent empty sessions on a probe.
        let mut eligible = product
            .usable_agents()
            .filter(|a| {
                matches!(a.id.as_str(), "claude" | "antigravity" | "codex")
                    && a.auth.state != AuthState::Required
            })
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>();
        eligible.sort_by_key(|id| *id == "codex");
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
                .filter(|_| self.selected.is_empty() && eligible.contains(&product.agent.as_str()))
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
