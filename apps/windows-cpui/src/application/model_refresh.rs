use super::{Conversation, Pending, PreviewStep, Value, assets, json};
use arco_proto::conversation::ModelTarget;

impl Conversation {
    fn refresh_workspace(&self, thread: &str, intent: &Value) -> Option<String> {
        let route = self.product.continuity.routes.get(thread)?;
        let current = self.product.thread.as_ref()?;
        if self.selected != thread
            || current.id != thread
            || route.send_generation != Some(self.generation)
            || json!(route.target) != intent["target"]
        {
            return None;
        }
        current.cwd.clone().filter(|cwd| !cwd.is_empty())
    }

    pub(super) fn refresh_route_model(&mut self, thread: &str, intent: &Value) -> bool {
        let Some(cwd) = self.refresh_workspace(thread, intent) else {
            return false;
        };
        let target = &self.product.continuity.routes[thread].target;
        let selected = json!({(target.option_id.clone()): target.model});
        self.rpc(
            "agents.options",
            json!({"cwd":cwd, "agentId":target.agent_id, "selected":selected, "prepare":true}),
            Pending::RoutePreview(thread.into(), intent.clone(), PreviewStep::Options),
        );
        true
    }

    pub(super) fn continue_model_refresh(
        &mut self,
        thread: String,
        mut intent: Value,
        step: PreviewStep,
        reply: Value,
    ) {
        let Some(cwd) = self.refresh_workspace(&thread, &intent) else {
            return;
        };
        if matches!(step, PreviewStep::Options) {
            self.rpc(
                "conversations.targets",
                json!({"cwd":cwd}),
                Pending::RoutePreview(thread, intent, PreviewStep::Targets),
            );
            return;
        }
        let route = self.product.continuity.routes.get_mut(&thread).unwrap();
        let rows = serde_json::from_value::<Vec<ModelTarget>>(reply).unwrap_or_default();
        // An upgrade may change display metadata. Never substitute another account or model.
        let Some(row) = rows.iter().find(|row| {
            let t = &row.target;
            t.agent_id == route.target.agent_id
                && t.account == route.target.account
                && t.option_id == route.target.option_id
                && t.model == route.target.model
        }) else {
            route.dismiss_review();
            route.send_error = Some(
                if assets::language(&self.product.prefs).starts_with("zh") {
                    "所选账号或模型已不可用，请重新选择。"
                } else {
                    "The selected account or model is unavailable. Choose another model."
                }
                .into(),
            );
            return;
        };
        route.target.version.clone_from(&row.target.version);
        route.target.label.clone_from(&row.target.label);
        route.update_access_mode(&rows, self.product.thread.as_ref(), &self.product.options);
        intent["target"] = json!(route.target);
        self.product.continuity.switch_menu.targets = rows;
        self.mark_draft(&thread);
        let pending = Pending::RoutePreview(thread, intent.clone(), PreviewStep::Refreshed);
        intent["clientMessageId"] = json!(uuid::Uuid::new_v4().to_string());
        self.rpc("conversations.preview", intent, pending);
    }
}

#[cfg(all(test, windows))]
#[test]
fn refreshes_only_the_selected_model_once_before_delivery() {
    use crate::completions::Selection;
    for scenario in [
        "send",
        "earlier-source",
        "changed",
        "late",
        "edited",
        "missing",
    ] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let id = app.selected.clone();
        let mut target = json!({"agentId":"codex-0123456789abcdef","account":"Pro","optionId":"model",
            "model":"astra","label":"Astra","version":"old","inference":{"effort":"high"}});
        let mut route = Selection::new(
            serde_json::from_value(target.clone()).unwrap(),
            0,
            String::new(),
        );
        route.notice_shown = true;
        app.product.continuity.routes.insert(id.clone(), route);
        app.drafts.insert(id.clone(), "  Continue  ".into());
        app.send_draft();
        let stale = "Refresh the model catalogue";
        app.reject_reply(app.product.next, "bad_request".into(), stale.into());
        assert!(matches!(
            app.product.pending[&app.product.next],
            Pending::RoutePreview(_, _, PreviewStep::Options)
        ));
        app.send_draft();
        assert_eq!(app.product.pending.len(), 1);
        app.receive_reply(app.product.next, json!({"options":[]}));
        let query = app.product.next;
        assert!(matches!(
            app.product.pending[&query],
            Pending::RoutePreview(_, _, PreviewStep::Targets)
        ));
        target["version"] = json!("new");
        target["label"] = json!("Updated");
        target.as_object_mut().unwrap().remove("inference");
        match scenario {
            "changed" => target["account"] = json!("Other"),
            "late" => app.generation += 1,
            "edited" => {
                app.drafts.insert(id.clone(), "Edited".into());
            }
            _ => {}
        }
        app.receive_reply(query, json!([target]));
        if matches!(scenario, "changed" | "late") {
            assert_eq!(app.product.next, query);
            assert_eq!(app.product.continuity.routes[&id].target.version, "old");
            continue;
        }
        let retry = app.product.next;
        let Pending::RoutePreview(_, params, PreviewStep::Refreshed) = &app.product.pending[&retry]
        else {
            panic!("missing refreshed preview");
        };
        assert_eq!(params["target"]["version"], "new");
        assert_eq!(params["target"]["inference"]["effort"], "high");
        assert_eq!(params["content"][0]["text"], "  Continue  ");
        if scenario == "missing" {
            app.reject_reply(retry, "bad_request".into(), stale.into());
            assert_eq!(app.product.next, retry);
            assert_eq!(app.drafts[&id], "  Continue  ");
            continue;
        }
        let mut answer = json!({"source":"antigravity · ?","destination":"codex-0123456789abcdef · Pro",
            "digest":"new","text":"context","tokens":4,"available":2000,"spent":0,"warning":false,
            "truncated":false,"resume":false,"requiresAccess":true,"enrolls":true,
            "access":["Target inherited · approvalPolicy=never (elevated)","Target inherited · mode=default",
                "Target inherited · permissions=:workspace"],
            "omissions":[],"sections":[]});
        if scenario == "earlier-source" {
            answer["access"]
                .as_array_mut()
                .unwrap()
                .push(json!("Earlier source · codex · Pro"));
        }
        app.receive_reply(retry, answer.clone());
        app.receive_reply(retry, answer);
        if scenario == "earlier-source" {
            app.send_draft();
            assert_eq!(app.drafts[&id], "  Continue  ");
            assert!(app.product.pending.is_empty());
            assert!(app.product.continuity.routes[&id].send_error.is_some());
        } else if scenario == "edited" {
            assert_eq!(app.drafts[&id], "Edited");
            assert!(app.product.pending_sends.is_empty());
        } else {
            assert_eq!(app.product.pending.len(), 1);
            assert!(
                matches!(&app.product.pending[&app.product.next], Pending::Sent {
                method: "conversations.submit", params, ..
            } if params["approval"]=="new" && params["content"][0]["text"]=="  Continue  "
                && params["currentSourceOnly"] == true && params["approvedSources"] == json!([]))
            );
        }
    }
}
