use super::*;
use crate::{interaction::Pending, session::Stream};
use arco_agent_api::{ChildInput, ChildThreadState, SessionEvent};
use arco_proto::ThreadStatus;

/// How many children the app server is followed for at a time.
const CHILDREN: usize = 256;

/// A thread that Codex runs inside the session of another one. Every connection hears of all that
/// happens in it.
pub(crate) struct Child {
    /// The session that runs it. Its first events can come before Codex names it there.
    owner: Weak<Live>,
    pub(super) stream: Arc<Stream>,
    /// Codex has created it idle, and its first turn is about to begin.
    begins: bool,
}

impl Child {
    fn led_by(&self, session: &Live) -> bool {
        std::ptr::eq(self.owner.as_ptr(), session)
    }

    fn in_use(&self) -> bool {
        self.owner.strong_count() > 0 && self.stream.in_use()
    }
}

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

/// The place of a child among the agents of its conversation, such as `/root/review`. Codex names
/// one for children that only their parent sets to work.
pub(crate) fn agent_path(thread: &Value) -> Option<&str> {
    arco_agent_api::codex_spawn_field(&thread["source"], "agent_path", "agentPath")
        .or_else(|| thread["agentPath"].as_str())
}

pub(crate) fn task_name(path: Option<&str>) -> Option<String> {
    arco_agent_api::codex_task_name(&Value::Null, path).map(str::to_owned)
}

pub(crate) fn child_input(thread: &Value) -> ChildInput {
    match thread["canAcceptDirectInput"].as_bool() {
        Some(true) => ChildInput::Direct,
        Some(false) if agent_path(thread).is_some() => ChildInput::Relayed,
        _ => ChildInput::None,
    }
}

impl AppState {
    /// The session that runs a conversation: its own, or that of the conversation it is a child of.
    fn owner(&self, thread: &str) -> Option<Arc<Live>> {
        (self.threads.get(thread))
            .or_else(|| Some(&self.children.get(thread)?.owner))
            .and_then(Weak::upgrade)
    }

    fn child(&mut self, id: &str) -> Option<&mut Child> {
        if self.children.len() >= CHILDREN && !self.children.contains_key(id) {
            self.children.retain(|_, child| child.in_use());
            if self.children.len() >= CHILDREN {
                return None;
            }
        }
        let child = self.children.entry(id.to_owned());
        Some(child.or_insert_with(|| Child {
            owner: Weak::new(),
            stream: Arc::new(Stream::of_child()),
            begins: false,
        }))
    }

    pub(crate) fn track_child(&mut self, child: &str, owner: &Arc<Live>) {
        if let Some(child) = self.child(child) {
            child.owner = Arc::downgrade(owner);
        }
    }

    /// Where a notification about a thread without a session of its own goes.
    pub(super) fn child_stream(&mut self, id: &str, method: &str) -> Option<Arc<Stream>> {
        let works = method.starts_with("turn/") || method.starts_with("item/");
        if !works && !self.children.contains_key(id) {
            return None;
        }
        let child = self.child(id)?;
        child.begins &= method != "turn/started";
        Some(child.stream.clone())
    }

    pub(crate) fn led_child(&self, id: &str, owner: &Live) -> Option<Arc<Stream>> {
        let child = self.children.get(id)?;
        child.led_by(owner).then(|| child.stream.clone())
    }

    /// Whether a child is in a turn or about to begin its first one.
    pub(crate) fn child_works(&self, id: &str) -> bool {
        let child = self.children.get(id);
        child.is_some_and(|child| child.begins || child.stream.works())
    }

    /// Where a child asks the user something, as long as the session that runs it is here.
    pub(super) fn asking_child(&self, id: &str) -> Option<Arc<Stream>> {
        let child = self.children.get(id)?;
        (child.owner.strong_count() > 0).then(|| child.stream.clone())
    }

    /// The session goes away, and nobody hears of its children any more. Returns what they ask.
    pub(crate) fn close_children(&mut self, owner: &Live) -> Vec<Pending> {
        let mut asked = Vec::new();
        self.children.retain(|_, child| {
            let stays = !child.led_by(owner);
            if !stays {
                asked.extend(child.stream.asked());
                child.stream.close(None);
            }
            stays
        });
        asked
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
                let Some(owner) = self.owner(parent) else {
                    return;
                };
                self.track_child(child, &owner);
                (
                    owner,
                    child,
                    ChildThreadState {
                        input: Some(child_input(thread)),
                        status: reported_status(&thread["status"]),
                        model: mapping::string(thread, "model"),
                        effort: reported_effort(thread, "reasoningEffort"),
                        task: task_name(agent_path(thread)),
                    },
                )
            }
            "thread/closed" | "thread/status/changed"
                if method == "thread/closed" || params["status"]["type"] == "notLoaded" =>
            {
                let Some(child) = params["threadId"].as_str() else {
                    return;
                };
                let Some(gone) = self.children.remove(child) else {
                    return;
                };
                gone.stream.close(None);
                let Some(parent) = gone.owner.upgrade() else {
                    return;
                };
                (
                    parent,
                    child,
                    ChildThreadState {
                        input: Some(ChildInput::None),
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
                let Some(owner) = self.owner(parent) else {
                    return;
                };
                let kind = item["kind"].as_str();
                let unknown = !self.children.contains_key(child);
                if matches!(kind, Some("started" | "interacted")) {
                    self.track_child(child, &owner);
                }
                // Codex reports this twice, and the second time can come after its turn began.
                if unknown
                    && kind == Some("started")
                    && let Some(child) = self.children.get_mut(child)
                {
                    child.begins = true;
                }
                let task = task_name(item["agentPath"].as_str());
                let status = match kind {
                    Some("started" | "interacted") => Some(ThreadStatus::Running),
                    // The end of its turn is still to come, and its parent can go on with it.
                    Some("interrupted" | "completed") => Some(ThreadStatus::Idle),
                    _ => return,
                };
                (
                    owner,
                    child,
                    ChildThreadState {
                        status,
                        // Codex takes nothing from outside for the children that it reports so.
                        input: (kind == Some("started") && task.is_some())
                            .then_some(ChildInput::Relayed),
                        model: mapping::string(item, "model"),
                        effort: (kind == Some("started"))
                            .then(|| reported_effort(item, "reasoningEffort"))
                            .flatten(),
                        task,
                    },
                )
            }
            "thread/status/changed" | "thread/settings/updated" => {
                let Some(child) = params["threadId"].as_str() else {
                    return;
                };
                let Some(known) = self.children.get(child) else {
                    return;
                };
                let Some(parent) = known.owner.upgrade() else {
                    return;
                };
                let update = if method == "thread/status/changed" {
                    let Some(status) = reported_status(&params["status"]) else {
                        return;
                    };
                    if known.begins && status == ThreadStatus::Idle {
                        // This is no end of its work.
                        return;
                    }
                    ChildThreadState {
                        status: Some(status),
                        ..Default::default()
                    }
                } else {
                    let settings = &params["threadSettings"];
                    ChildThreadState {
                        model: mapping::string(settings, "model"),
                        effort: reported_effort(settings, "effort"),
                        ..Default::default()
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
