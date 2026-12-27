use super::*;
use arco_agent_api::{ChildCall, EventSink, StartRequest, children};
use arco_proto::CHILD_TOOLS;
use std::path::Path;

pub(crate) fn is_child_tool(params: &Value) -> bool {
    params["namespace"].is_null()
        && params["tool"]
            .as_str()
            .is_some_and(|tool| CHILD_TOOLS.contains(&tool))
}

/// Codex stores this definition on the new thread and offers no way to change it later. So it
/// describes choices that can grow, such as the agents, in words and leaves the check to Arco.
pub(crate) fn child_tools() -> Value {
    let mut tools = children::definitions(&children::Wording {
        agents: "The agent to give the task to, by its name in Arco, such as codex, claude, pi, antigravity (or agy) or dario. Leave it out for another session of your own kind.",
        longest_wait: None,
    });
    for tool in tools.as_array_mut().into_iter().flatten() {
        tool["type"] = json!("function");
    }
    tools
}

/// Reads a call as the agent made it. Whether the child exists and may be used is for the core.
fn child_call(params: &Value) -> Result<ChildCall> {
    children::call(
        params["tool"].as_str().unwrap_or_default(),
        params["callId"].as_str(),
        &params["arguments"],
    )
}

pub(crate) fn launch_policy(reply: &Value, sandbox: &str) -> Option<Value> {
    if !reply[sandbox].is_object()
        || reply["approvalPolicy"].is_null()
        || !reply["cwd"].is_string()
        || !reply["modelProvider"].is_string()
        || !reply["approvalsReviewer"].is_string()
        || !reply["runtimeWorkspaceRoots"].is_array()
    {
        return None;
    }
    Some(
        json!({"sandbox":reply[sandbox],"activePermissionProfile":reply["activePermissionProfile"],
        "approvalPolicy":reply["approvalPolicy"],"approvalsReviewer":reply["approvalsReviewer"],
        "environments":reply["thread"]["environments"],"disabledPluginIds":reply["disabledPluginIds"],
        "cwd":reply["cwd"],"modelProvider":reply["modelProvider"],"runtimeWorkspaceRoots":reply["runtimeWorkspaceRoots"]}),
    )
}

fn is_folder(value: &Value, folder: &Path) -> bool {
    let plain = |path: &str| {
        let path = path.strip_prefix(r"\\?\").unwrap_or(path).to_owned();
        if cfg!(windows) {
            path.to_lowercase()
        } else {
            path
        }
    };
    let folder = folder.to_string_lossy();
    value
        .as_str()
        .is_some_and(|value| plain(value) == plain(&folder))
}

/// The folders in which a child in `cwd` works. One with a folder of its own gets only that: Codex
/// would let it write in every folder named here.
pub(crate) fn child_roots(parent: &Value, cwd: &Path) -> Value {
    if is_folder(&parent["cwd"], cwd) {
        parent["runtimeWorkspaceRoots"].clone()
    } else {
        json!([cwd])
    }
}

/// Where the commands of a child in `cwd` run: in the environments of its parent. One with a folder
/// of its own has that in each of them in the place of the parent's, which Codex would add to the
/// folders that it may write in.
pub(crate) fn child_environments(parent: &Value, cwd: &Path) -> Value {
    let mut environments = parent["environments"].clone();
    if is_folder(&parent["cwd"], cwd) {
        return environments;
    }
    for environment in environments.as_array_mut().into_iter().flatten() {
        if environment["cwd"] == parent["cwd"] {
            environment["cwd"] = json!(cwd);
            if let Some(roots) = environment.get_mut("runtimeWorkspaceRoots") {
                *roots = json!([cwd]);
            }
        }
    }
    environments
}

/// Whether Codex started a child in `cwd` with the access of its parent. A folder of its own takes
/// the place of the parent's folders, and it may write in no other that the parent may not.
pub(crate) fn has_access_of(parent: &Value, reply: &Value, cwd: &Path) -> bool {
    let Some(mut child) = launch_policy(reply, "sandbox") else {
        return false;
    };
    if !is_folder(&parent["cwd"], cwd) {
        let there = |value: &Value| is_folder(value, cwd);
        let roots = child["runtimeWorkspaceRoots"].as_array();
        if !there(&child["cwd"]) || !roots.is_some_and(|roots| roots.iter().all(there)) {
            return false;
        }
        let writable = |policy: &Value| policy["sandbox"]["writableRoots"].as_array().cloned();
        if let Some(writes) = writable(&child) {
            let may = writable(parent).unwrap_or_default();
            if !writes.iter().all(|folder| may.contains(folder)) {
                return false;
            }
            child["sandbox"]["writableRoots"] = parent["sandbox"]["writableRoots"].clone();
        }
        let own = child["environments"].as_array_mut().into_iter().flatten();
        let parents = parent["environments"].as_array().into_iter().flatten();
        for (own, parents) in own.zip(parents) {
            if parents["cwd"] != parent["cwd"] {
                continue;
            }
            let roots = own["runtimeWorkspaceRoots"].as_array();
            if !there(&own["cwd"]) || roots.is_some_and(|roots| !roots.iter().all(there)) {
                return false;
            }
            for field in ["cwd", "runtimeWorkspaceRoots"] {
                if let Some(value) = own.get_mut(field) {
                    *value = parents[field].clone();
                }
            }
        }
        for field in ["cwd", "runtimeWorkspaceRoots"] {
            child[field] = parent[field].clone();
        }
    }
    child == *parent
}

#[test]
fn a_child_with_its_own_folder_cannot_write_in_that_of_its_parent() {
    // As Codex 0.179.0 answers `thread/start`. Without a list of environments it takes the usual one.
    let reply = |cwd: &str, roots: Value, writable: Value, profile: &str| {
        let environment = json!({"environmentId": "local", "cwd": roots[0],
            "runtimeWorkspaceRoots": roots});
        json!({"cwd": cwd, "runtimeWorkspaceRoots": roots, "approvalPolicy": "on-request",
            "approvalsReviewer": "user", "modelProvider": "openai",
            "thread": {"environments": [environment]},
            "activePermissionProfile": {"id": profile, "extends": null},
            "sandbox": {"type": "workspaceWrite", "writableRoots": writable, "networkAccess": false,
                "excludeTmpdirEnvVar": false, "excludeSlashTmp": false}})
    };
    let workspace = ":workspace";
    let parent = reply("/work", json!(["/work"]), json!([]), workspace);
    let parent = launch_policy(&parent, "sandbox").unwrap();
    let (work, own) = (Path::new("/work"), Path::new("/own"));
    assert_eq!(child_roots(&parent, work), json!(["/work"]));
    assert_eq!(child_roots(&parent, own), json!(["/own"]));
    let same = reply("/work", json!(["/work"]), json!([]), workspace);
    assert!(has_access_of(&parent, &same, work));
    let apart = reply("/own", json!(["/own"]), json!([]), workspace);
    assert!(has_access_of(&parent, &apart, own));
    for wider in [
        // What Codex makes of the roots of the parent.
        reply("/own", json!(["/work"]), json!(["/work"]), workspace),
        reply("/own", json!(["/own"]), json!(["/work"]), workspace),
        reply("/work", json!(["/work"]), json!([]), workspace),
        reply("/own", json!(["/own"]), json!([]), ":danger-full-access"),
    ] {
        assert!(!has_access_of(&parent, &wider, own), "{wider}");
    }
    // The user gave the parent another folder. The child does without it.
    let parent = reply(
        "/work",
        json!(["/work", "/more"]),
        json!(["/more"]),
        workspace,
    );
    let parent = launch_policy(&parent, "sandbox").unwrap();
    assert!(has_access_of(&parent, &apart, own));
}

#[test]
fn a_child_works_in_the_environments_of_its_parent() {
    let local = |folder: &str| json!({"environmentId": "local", "cwd": folder, "runtimeWorkspaceRoots": [folder]});
    let remote = json!({"environmentId": "remote", "cwd": "/srv", "runtimeWorkspaceRoots": []});
    let reply = |cwd: &str, environments: Value| {
        json!({"cwd": cwd, "runtimeWorkspaceRoots": [cwd], "approvalPolicy": "on-request",
            "approvalsReviewer": "user", "modelProvider": "openai",
            "thread": {"environments": environments}, "sandbox": {"type": "dangerFullAccess"}})
    };
    let (work, own) = (Path::new("/work"), Path::new("/own"));
    for (parents, childs) in [
        (json!([local("/work")]), json!([local("/own")])),
        (
            json!([local("/work"), remote]),
            json!([local("/own"), remote]),
        ),
        // An early version of Codex does not name the folders of an environment, or none at all.
        (
            json!([{"environmentId": "local", "cwd": "/work"}]),
            json!([{"environmentId": "local", "cwd": "/own"}]),
        ),
        (json!([]), json!([])),
        (Value::Null, Value::Null),
    ] {
        let parent = launch_policy(&reply("/work", parents.clone()), "sandbox").unwrap();
        assert_eq!(child_environments(&parent, work), parents);
        assert_eq!(child_environments(&parent, own), childs);
        assert!(
            has_access_of(&parent, &reply("/own", childs), own),
            "{parents}"
        );
        // One more, or another one, is not what the parent has.
        for other in [
            json!([local("/own"), local("/own"), local("/own")]),
            json!([{"environmentId": "other", "cwd": "/own", "runtimeWorkspaceRoots": ["/own"]}]),
        ] {
            assert!(
                !has_access_of(&parent, &reply("/own", other), own),
                "{parents}"
            );
        }
    }
    // The folder of the parent stays out of reach.
    let parent = launch_policy(&reply("/work", json!([local("/work")])), "sandbox").unwrap();
    assert!(!has_access_of(
        &parent,
        &reply("/own", json!([local("/work")])),
        own
    ));
}

impl super::State {
    pub(super) fn allows_child_edits(&self) -> bool {
        self.selected.get("mode").is_none_or(|m| m == "default")
            // One that Codex did not report, or that Arco does not know, keeps no child from work.
            && self
                .child_policy
                .as_ref()
                .is_none_or(|policy| policy["sandbox"]["type"] != "readOnly")
    }

    pub(super) fn activate_child_policy(&mut self, turn: String) {
        if self.active.as_ref() != Some(&turn) {
            self.child_edits_at_start = self.allows_child_edits();
        }
        self.active = Some(turn);
    }
}

#[test]
fn cross_agent_edits_require_a_writable_parent_for_the_entire_turn() {
    let mut state = super::State::default();
    state.activate_child_policy("initial".into());
    assert!(
        state.child_edits_at_start,
        "an unknown policy limits nothing"
    );
    state.child_policy =
        Some(json!({"sandbox":{"type":"readOnly"},"activePermissionProfile":{"id":"custom"}}));
    state.activate_child_policy("a".into());
    state.child_policy = Some(json!({"sandbox":{"type":"workspaceWrite"}}));
    state.activate_child_policy("a".into());
    assert!(!state.child_edits_at_start);
    state.activate_child_policy("b".into());
    assert!(state.child_edits_at_start);
    state.selected.insert("mode".into(), "plan".into());
    assert!(!state.allows_child_edits());
}

impl Live {
    fn child_request(&self, id: &Id, params: &Value) -> Result<SessionEvent> {
        let turn = params["turnId"]
            .as_str()
            .ok_or_else(|| bad_request("Missing parent turn"))?;
        if !self.child_request_current(turn) || !self.heard() {
            return Err(bad_request("The parent turn is no longer active"));
        }
        Ok(SessionEvent::ChildTool {
            request: id.clone(),
            turn: turn.into(),
            call: child_call(params)?,
        })
    }

    pub(super) async fn request_child(&self, id: Id, params: &Value) -> bool {
        match self.child_request(&id, params) {
            Ok(event) => self.emit(event),
            Err(error) => self.finish_child_request(id, Err(error)).await,
        }
        true
    }

    pub(crate) fn child_policy_matches(&self, turn: &str, policy: &Value) -> bool {
        let state = self.state.lock().unwrap();
        !state.closed
            && !state.cancelling
            && state.active.as_deref() == Some(turn)
            && state.child_policy.as_ref() == Some(policy)
    }

    pub(super) async fn launch_child(
        &self,
        turn: &str,
        mut req: StartRequest,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        let policy = {
            let state = self.state.lock().unwrap();
            let policy = state.child_policy.clone().ok_or_else(|| {
                bad_request("Codex did not report the parent's effective permissions")
            })?;
            for key in [
                "permissions",
                "sandbox",
                "approvalPolicy",
                "mode",
                "model",
                "effort",
            ] {
                if let Some(value) = state.selected.get(key) {
                    req.options
                        .entry(key.into())
                        .or_insert_with(|| value.clone());
                }
            }
            policy
        };
        if !self.child_policy_matches(turn, &policy) {
            return Err(bad_request("The parent turn changed"));
        }
        App::start_conversation(self.app.clone(), req, sink, Some((self, turn, policy))).await
    }
}
