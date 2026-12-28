//! A message that goes to another agent, account or model. The core prepares the switch, and the
//! message follows as soon as it has answered. Nobody is asked in between: who chooses a model and
//! presses Send wants the conversation to go on there.
use super::{Conversation, Pending, PreviewStep, Value, json};
use arco_agent_api::TARGET_ACCESS_WIDER;
use arco_proto::conversation::{ModelTarget, Preview, Target};
use std::sync::Arc;

/// How often a switch is tried again for a reason that has nothing to do with it.
const RETRIES: u8 = 3;

/// A message on its way to the selected model.
#[derive(Default)]
pub(crate) struct Switching {
    retries: u8,
    cwd: String,
    /// RoutePreview holds just the message ID while the backend and the bubble share this body.
    preview: Option<Arc<Value>>,
    /// The user stays with the model that the conversation has.
    pub(crate) cancelled: bool,
}

/// What has to be done again before the same message can go out. The core knows then that nothing
/// was sent.
#[derive(Debug, PartialEq)]
enum Stale {
    /// The conversation, or what it may do, changed since the preview.
    Preview,
    /// The list of models is from before an update.
    Models,
}

fn stale(code: &str, message: &str) -> Option<Stale> {
    if code == "delivery_unknown" {
        return None;
    }
    match message {
        "Refresh the model catalogue"
        | "Model no longer available"
        | "Model setting no longer available" => Some(Stale::Models),
        "Review refreshed context before sending" => Some(Stale::Preview),
        _ => {
            // The last two come from older cores, which compared the access word by word.
            let reasons = [
                "Conversation changed or still has pending work",
                "Target permissions changed",
                "Live model or access differs",
            ];
            let known = reasons.iter().any(|reason| message.starts_with(reason));
            known.then_some(Stale::Preview)
        }
    }
}

/// An older core describes the access and leaves the rest to its client. Returns what is marked as
/// elevated for the destination and was not in the conversation.
fn wider(access: &[String]) -> Option<&str> {
    let settings = |target: bool| {
        access.iter().filter_map(move |label| {
            let (origin, setting) = label.split_once(" · ")?;
            let wanted = if target {
                origin.starts_with("Target")
            } else {
                origin == "Source"
            };
            let elevated = setting.ends_with(" (elevated)");
            let id = setting.split('=').next().unwrap_or_default();
            wanted.then_some((id, setting, elevated))
        })
    };
    let had = |id: &str| {
        let same = settings(false).find(|own| own.0 == id);
        // Another agent has other names for it.
        same.map_or_else(|| settings(false).any(|own| own.2), |own| own.2)
    };
    let mut target = settings(true);
    target
        .find(|(id, _, elevated)| *elevated && !had(id))
        .map(|(_, setting, _)| setting)
}

// A retry carries neither the previous approval and handoff nor the owner's budget.
fn switch_intent(thread: &str, target: &Target, content: Value, receipt: &str) -> Value {
    let mut intent = json!({"threadId": thread, "target": target,
        "carryAccess": true, "clientMessageId": receipt});
    intent["content"] = content;
    intent
}

impl Conversation {
    pub(super) fn begin_switch(&mut self, thread: &str, content: Value, receipt: &str) {
        let current = self.product.thread.as_ref();
        let cwd = current.and_then(|thread| thread.cwd.clone());
        let Some(selection) = self.product.continuity.routes.get_mut(thread) else {
            return;
        };
        selection.send_error = None;
        selection.sending = Some(Switching {
            cwd: cwd.unwrap_or_default(),
            ..Switching::default()
        });
        let intent = switch_intent(thread, &selection.target, content, receipt);
        self.preview_switch(thread.to_owned(), intent);
    }

    fn preview_switch(&mut self, thread: String, intent: Value) {
        let Some(sending) = self
            .product
            .continuity
            .routes
            .get_mut(&thread)
            .and_then(|selection| selection.sending.as_mut())
        else {
            return;
        };
        let intent = Arc::new(intent);
        sending.preview = Some(intent.clone());
        if self.draft_owner() == thread {
            self.show_outgoing(&thread, "conversations.preview", &intent);
        }
        let pending = Pending::RoutePreview(
            thread,
            intent["clientMessageId"].clone(),
            PreviewStep::Preview,
        );
        self.queue_rpc(pending, |id| {
            crate::backend::Command::Submission(id, "conversations.preview", intent)
        });
    }

    pub(super) fn take_preview(&mut self, thread: &str, id: &Value) -> Option<Arc<Value>> {
        self.product
            .continuity
            .routes
            .get_mut(thread)?
            .sending
            .as_mut()?
            .preview
            .take_if(|intent| intent["clientMessageId"] == *id)
    }

    /// Whether the user still waits for this message to go to this model.
    fn continue_switch(&mut self, thread: &str, intent: &Value) -> bool {
        let Some(selection) = self.product.continuity.routes.get(thread) else {
            return false;
        };
        let Some(sending) = &selection.sending else {
            return false;
        };
        if json!(selection.target) != intent["target"] {
            return false;
        }
        // A successful preview can cross a cancellation. No submission will follow it.
        if sending.cancelled {
            self.cancel_switch(thread);
            return false;
        }
        true
    }

    pub(super) fn switch_prepared(&mut self, thread: String, id: Value, reply: Value) {
        let Some(intent) = self.take_preview(&thread, &id) else {
            return;
        };
        if !self.continue_switch(&thread, &intent)
            || self.product.pending_sends.contains(&thread)
            || self.product.recovery.contains_key(&thread)
        {
            return;
        }
        let preview = match serde_json::from_value::<Preview>(reply) {
            Ok(preview) => preview,
            Err(error) => return self.end_switch(&thread, error.to_string()),
        };
        if !preview.access_checked
            && let Some(setting) = wider(&preview.access)
        {
            let reason = format!("{TARGET_ACCESS_WIDER}{setting}");
            return self.end_switch(&thread, reason);
        }
        let draft = self.outgoing_draft(&thread);
        if !draft.matches_content(self, &thread, &intent["content"]) {
            // The user goes on writing, so this is not the message any more that they sent.
            let selection = self.product.continuity.routes.get_mut(&thread);
            let sending = selection.and_then(|selection| selection.sending.take());
            if sending.is_some_and(|sending| sending.retries > 0) {
                self.end_switch(&thread, CHANGED_MEANWHILE.into());
            }
            return;
        }
        // The core keeps the history within what the model takes. Without any room left the message
        // goes alone.
        let history = if preview.tokens <= preview.available {
            preview.text
        } else {
            String::new()
        };
        let earlier = |label: &&String| label.starts_with("Earlier source · ");
        let earlier: Vec<_> = preview.access.iter().filter(earlier).collect();
        // The submission replaces the bubble. Reuse the preview's allocation once the RPC lets go.
        if self.draft_owner() == thread {
            self.product.composer.outgoing.remove(&thread);
        }
        let mut intent = Arc::unwrap_or_clone(intent);
        intent["approval"] = Value::String(preview.digest);
        intent["allowAccessChange"] = json!(true);
        intent["allowTransfer"] = json!(!history.is_empty());
        intent["approvedSources"] = json!(earlier);
        intent["handoff"] = Value::String(history);
        intent["clientMessageId"] = Value::String(uuid::Uuid::new_v4().to_string());
        self.dispatch_submission(
            thread,
            "conversations.submit",
            super::submission::FirstSend::new(draft, intent),
        );
    }

    /// The core or the agent turned the switch down. If nothing is wrong with it, it is tried again,
    /// because the user has pressed Send already. A message that may have arrived is left alone.
    pub(super) fn switch_refused(
        &mut self,
        thread: &str,
        params: &mut Arc<Value>,
        code: &str,
        message: String,
        uncertain: bool,
    ) {
        let mut routes = self.product.continuity.routes.get_mut(thread).into_iter();
        let selection = routes.find(|selection| json!(selection.target) == params["target"]);
        let Some(selection) = selection else {
            return self.show_failure(message);
        };
        let sending = selection.sending.take().unwrap_or_default();
        if sending.cancelled && !uncertain && !self.product.recovery.contains_key(thread) {
            self.cancel_switch(thread);
            return;
        }
        if !uncertain
            && sending.retries < RETRIES
            && params["recoverOnly"] != true
            && !sending.cwd.is_empty()
            && let Some(stale) = stale(code, &message)
        {
            let cwd = sending.cwd.clone();
            selection.sending = Some(Switching {
                retries: sending.retries + 1,
                ..sending
            });
            self.product.composer.outgoing.remove(thread);
            let content = match Arc::get_mut(params) {
                Some(params) => params["content"].take(),
                None => params["content"].clone(),
            };
            let intent = switch_intent(
                thread,
                &selection.target,
                content,
                &uuid::Uuid::new_v4().to_string(),
            );
            match stale {
                Stale::Preview => self.preview_switch(thread.to_owned(), intent),
                Stale::Models => self.refresh_models(thread.to_owned(), intent, cwd),
            }
            return;
        }
        self.end_switch(thread, message);
    }

    /// Says in one line why the message was not sent. It is in the editor again.
    fn end_switch(&mut self, thread: &str, message: String) {
        self.show_failure(message);
        let visible = self.draft_owner() == thread;
        if let Some(selection) = self.product.continuity.routes.get_mut(thread) {
            selection.sending = None;
            selection.send_error = Some(self.status.clone());
            if visible {
                // The message box says it already.
                self.status.clear();
            }
        }
    }

    fn refresh_models(&mut self, thread: String, intent: Value, cwd: String) {
        let target = &intent["target"];
        let option = target["optionId"].as_str().unwrap_or_default();
        let params = json!({"cwd": cwd, "agentId": target["agentId"], "prepare": true,
            "selected": {(option): target["model"]}});
        let pending = Pending::RoutePreview(thread, intent, PreviewStep::Options);
        self.rpc("agents.options", params, pending);
    }

    pub(super) fn models_refreshed(
        &mut self,
        thread: String,
        mut intent: Value,
        step: PreviewStep,
        reply: Value,
    ) {
        if !self.continue_switch(&thread, &intent) {
            return;
        }
        let selection = self.product.continuity.routes.get_mut(&thread).unwrap();
        if matches!(step, PreviewStep::Options) {
            let cwd = json!({"cwd": selection.sending.as_ref().unwrap().cwd});
            let pending = Pending::RoutePreview(thread, intent, PreviewStep::Targets);
            self.rpc("conversations.targets", cwd, pending);
            return;
        }
        let rows = serde_json::from_value::<Vec<ModelTarget>>(reply).unwrap_or_default();
        let target = &mut selection.target;
        // An update may change display metadata. Never substitute another account or model.
        let row = rows.iter().find(|row| {
            row.target.agent_id == target.agent_id
                && row.target.account == target.account
                && row.target.option_id == target.option_id
                && row.target.model == target.model
        });
        let Some(row) = row else {
            return self.end_switch(
                &thread,
                "The selected account or model is unavailable".into(),
            );
        };
        target.version.clone_from(&row.target.version);
        target.label.clone_from(&row.target.label);
        target.inference.retain(|id, value| {
            let mut settings = row.settings.iter().flatten();
            settings.any(|o| o.id == *id && o.choices.iter().any(|choice| choice.value == *value))
        });
        intent["target"] = json!(target);
        if self.selected == thread {
            let menu = &mut self.product.continuity.switch_menu;
            menu.enter(&selection.sending.as_ref().unwrap().cwd);
            menu.set_targets(rows);
        }
        self.mark_draft(&thread);
        self.preview_switch(thread, intent);
    }

    /// The conversation stays with the model that it has. What the user has written stays, too.
    pub(crate) fn cancel_switch(&mut self, thread: &str) {
        self.product.continuity.routes.remove(thread);
        self.mark_draft(thread);
        if self.draft_owner() == thread {
            self.product.composer.request_focus = true;
        }
    }
}

/// While a message was tried again, the user wrote more, and both are in the editor now.
const CHANGED_MEANWHILE: &str = "The message changed while it was being sent";

/// The reasons that only a switch has, in Chinese.
pub(super) fn reason_zh(message: &str) -> Option<String> {
    if let Some(setting) = message.strip_prefix(TARGET_ACCESS_WIDER) {
        return Some(format!("没有发送：换过去后的权限会比现在大（{setting}）。"));
    }
    let reason = match message {
        CHANGED_MEANWHILE => "发送期间你又写了内容，消息还没有发出，请再点一次发送。",
        "The selected account or model is unavailable" => "所选账号或模型已不可用，请重新选择。",
        "Token budget paused this send" => "会话用量已到上限，消息没有发出。可以在用量面板里调整。",
        "Model budget paused this send" => {
            "所选模型的用量已到上限，消息没有发出。可以在用量面板里调整。"
        }
        "Target unavailable" => "目标助手不可用，消息没有发出。请检查它是否已登录。",
        "Target cannot accept images" => "所选模型不能接收图片，消息没有发出。",
        _ => match stale("", message)? {
            Stale::Models => "所选模型或设置不可用，请重新选择。",
            Stale::Preview => "对话一直在变化，消息没有发出，请稍后再发。",
        },
    };
    Some(reason.into())
}

#[cfg(all(test, windows))]
#[path = "tests/switching.rs"]
mod tests;
