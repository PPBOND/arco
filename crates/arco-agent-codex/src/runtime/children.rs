use super::*;
use arco_agent_api::{ChildThreadState, SessionEvent};
use arco_proto::ThreadStatus;

pub(crate) fn reported_effort(object: &Value, key: &str) -> Option<Option<String>> {
    object.get(key).and_then(|v| {
        if v.is_null() {
            Some(None)
        } else {
            v.as_str().map(|s| Some(s.to_owned()))
        }
    })
}

pub(crate) fn reported_status(native: &Value) -> Option<ThreadStatus> {
    match native["type"].as_str()? {
        "active"
            if native["activeFlags"]
                .as_array()
                .is_some_and(|flags| !flags.is_empty()) =>
        {
            Some(ThreadStatus::AwaitingInput)
        }
        "active" => Some(ThreadStatus::Running),
        "idle" | "notLoaded" => Some(ThreadStatus::Idle),
        "systemError" => Some(ThreadStatus::Error),
        _ => None,
    }
}

impl AppState {
    pub(crate) fn track_child(&mut self, child: &str, owner: &Arc<Live>) {
        if self.child_parents.len() >= 256 {
            self.child_parents
                .retain(|_, parent| parent.strong_count() > 0);
        }
        if self.child_parents.len() < 256 || self.child_parents.contains_key(child) {
            self.child_parents
                .insert(child.into(), Arc::downgrade(owner));
        }
    }

    pub(super) fn observe_child(&mut self, method: &str, params: &Value) {
        let (parent, child, update) = match method {
            "thread/started" => {
                let thread = &params["thread"];
                let (Some(child), Some(parent)) =
                    (thread["id"].as_str(), thread["parentThreadId"].as_str())
                else {
                    return;
                };
                if child == parent {
                    return;
                }
                let Some(owner) = self.threads.get(parent).and_then(Weak::upgrade) else {
                    return;
                };
                self.track_child(child, &owner);
                (
                    owner,
                    child,
                    ChildThreadState {
                        direct_input: Some(
                            thread["canAcceptDirectInput"].as_bool().unwrap_or(false),
                        ),
                        status: reported_status(&thread["status"]),
                        model: mapping::string(thread, "model"),
                        effort: reported_effort(thread, "reasoningEffort"),
                    },
                )
            }
            "thread/closed" | "thread/status/changed"
                if method == "thread/closed" || params["status"]["type"] == "notLoaded" =>
            {
                let Some(child) = params["threadId"].as_str() else {
                    return;
                };
                let Some(parent) = self.child_parents.remove(child).and_then(|w| w.upgrade())
                else {
                    return;
                };
                (
                    parent,
                    child,
                    ChildThreadState {
                        direct_input: Some(false),
                        status: Some(ThreadStatus::Idle),
                        ..Default::default()
                    },
                )
            }
            "item/started" | "item/completed" if params["item"]["type"] == "subAgentActivity" => {
                let item = &params["item"];
                let (Some(parent), Some(child)) =
                    (params["threadId"].as_str(), item["agentThreadId"].as_str())
                else {
                    return;
                };
                if child == parent || child.is_empty() {
                    return;
                }
                let Some(owner) = self.threads.get(parent).and_then(Weak::upgrade) else {
                    return;
                };
                let kind = item["kind"].as_str();
                if matches!(kind, Some("started" | "interacted")) {
                    self.track_child(child, &owner);
                }
                let status = match kind {
                    Some("started" | "interacted") => Some(ThreadStatus::Running),
                    Some("interrupted" | "completed") => {
                        self.child_parents.remove(child);
                        Some(ThreadStatus::Idle)
                    }
                    _ => return,
                };
                (
                    owner,
                    child,
                    ChildThreadState {
                        status,
                        direct_input: None,
                        model: mapping::string(item, "model"),
                        effort: (kind == Some("started"))
                            .then(|| reported_effort(item, "reasoningEffort"))
                            .flatten(),
                    },
                )
            }
            "thread/status/changed" | "thread/settings/updated" => {
                let Some(child) = params["threadId"].as_str() else {
                    return;
                };
                let Some(parent) = self.child_parents.get(child).and_then(Weak::upgrade) else {
                    return;
                };
                let update = if method == "thread/status/changed" {
                    let Some(status) = reported_status(&params["status"]) else {
                        return;
                    };
                    ChildThreadState {
                        status: Some(status),
                        ..Default::default()
                    }
                } else {
                    let settings = &params["threadSettings"];
                    ChildThreadState {
                        status: None,
                        direct_input: None,
                        model: mapping::string(settings, "model"),
                        effort: reported_effort(settings, "effort"),
                    }
                };
                (parent, child, update)
            }
            _ => return,
        };
        parent.emit(SessionEvent::ChildState {
            native_id: child.to_owned(),
            state: update,
        });
    }
}
