//! What a conversation can do with the child sessions that it has: list them, put them away, give
//! one a folder of its own and end what it left running. This holds the words for the agents and
//! reads their calls.
use super::{Args, bad_request};
use crate::{ChildCall, Result};
use arco_proto::{ARCHIVE_CHILDREN_TOOL, LIST_CHILDREN_TOOL, START_CHILD_TOOL, STOP_CHILD_TOOL};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How a call that starts a child names these choices, beside its agent and model.
pub const SPEED: &str = "speed";
pub const WORKTREE: &str = "worktree";
/// The ids of the children that make room for the new one, one per line.
pub const REPLACES: &str = "replaces";

const ALL_READ: &str = "all_read";
const END_BACKGROUND: &str = "end_background";

/// Whether a tool is about all the children of a conversation. Its row then stands for none of them.
pub(super) fn is_about_many(tool: &str) -> bool {
    matches!(tool, LIST_CHILDREN_TOOL | ARCHIVE_CHILDREN_TOOL)
}

/// Adds this to the definitions of the tools.
pub(super) fn describe(tools: &mut Value) {
    let text = |about: &str| json!({"type":"string","description":about});
    let flag = |about: &str| json!({"type":"boolean","description":about});
    let ids = |about: &str| json!({"type":"array","items":{"type":"string"},"description":about});
    let Some(tools) = tools.as_array_mut() else {
        return;
    };
    let mut more = |tool: &str, name: &str, property: Value| {
        if let Some(tool) = tools.iter_mut().find(|known| known["name"] == tool) {
            tool["inputSchema"]["properties"][name] = property;
        }
    };
    more(
        START_CHILD_TOOL,
        WORKTREE,
        json!({"type":"string","enum":["none","changes","clean"],"description":"A Git worktree of its own, for a child that edits while others do: changes takes along what is not committed here, clean only the last commit. Arco never merges or removes it."}),
    );
    more(
        START_CHILD_TOOL,
        SPEED,
        text("fast, standard or a factor such as 1.5x, where the agent offers it"),
    );
    more(
        START_CHILD_TOOL,
        REPLACES,
        ids("Children to archive once this one has started"),
    );
    more(
        STOP_CHILD_TOOL,
        END_BACKGROUND,
        flag(
            "true also ends the processes that it left running, such as a server. Otherwise the result counts them.",
        ),
    );
    let tool = |name: &str, about: &str, properties: Value| {
        json!({"name":name,"description":about,"inputSchema":{
            "type":"object","properties":properties,"required":[],"additionalProperties":false}})
    };
    tools.push(tool(
        LIST_CHILDREN_TOOL,
        "List the children of this conversation with their ids, status, unread replies and worktrees, for example when you no longer have them in your context.",
        json!({"archived": flag("true lists the archived ones too")}),
    ));
    tools.push(tool(
        ARCHIVE_CHILDREN_TOOL,
        "Put away children that are done. Nothing is lost, and a message brings one back. Those that still work or that the user keeps are skipped with the reason.",
        json!({
            "ids": ids("These children"),
            ALL_READ: flag("true takes every child whose replies you have read"),
            "except": ids("Children that all_read leaves alone"),
        }),
    ));
}

impl Args<'_> {
    /// Some models give a single id without the list around it.
    fn ids(&self, name: &str) -> Result<Vec<String>> {
        let ids = self.get(name, "a list of ids", |value| match value {
            Value::String(id) => Some(vec![id.as_str()]),
            Value::Array(ids) => ids.iter().map(Value::as_str).collect(),
            _ => None,
        })?;
        let ids = ids.into_iter().flatten().map(str::trim);
        Ok(ids.filter(|id| !id.is_empty()).map(str::to_owned).collect())
    }
}

/// Reads a call of one of the tools above. `None` for the others.
pub(super) fn call(tool: &str, args: &Args<'_>) -> Result<Option<ChildCall>> {
    Ok(Some(match tool {
        STOP_CHILD_TOOL => ChildCall::Stop {
            id: args.needed("id")?,
            background: args.flag(END_BACKGROUND)?.unwrap_or_default(),
        },
        LIST_CHILDREN_TOOL => ChildCall::List {
            archived: args.flag("archived")?.unwrap_or_default(),
        },
        ARCHIVE_CHILDREN_TOOL => {
            let ids = args.ids("ids")?;
            let all_read = args.flag(ALL_READ)?.unwrap_or_default();
            if ids.is_empty() && !all_read {
                return Err(bad_request(format!(
                    "Name the children in ids, or set {ALL_READ}"
                )));
            }
            ChildCall::Archive {
                ids,
                all_read,
                except: args.ids("except")?,
            }
        }
        _ => return Ok(None),
    }))
}

/// The choices for a new child that the core takes care of itself.
pub(super) fn start_choices(args: &Args<'_>) -> Result<BTreeMap<String, String>> {
    let mut choices = BTreeMap::new();
    for name in [SPEED, WORKTREE] {
        choices.extend(args.text(name)?.map(|value| (name.to_owned(), value)));
    }
    let replaces = args.ids(REPLACES)?;
    if !replaces.is_empty() {
        choices.insert(REPLACES.into(), replaces.join("\n"));
    }
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use super::super::{Wording, call, definitions};
    use super::*;

    fn made(tool: &str, arguments: Value) -> Result<ChildCall> {
        call(tool, Some("call"), &arguments)
    }

    #[test]
    fn calls_from_an_earlier_definition_mean_what_they_did() {
        let stop = made(STOP_CHILD_TOOL, json!({"id": "codex:child"})).unwrap();
        let expected = ChildCall::Stop {
            id: "codex:child".into(),
            background: false,
        };
        assert_eq!(stop, expected);
        let start = json!({"title": "Check", "prompt": "Task", "wait": false});
        let ChildCall::Start { options, .. } = made(START_CHILD_TOOL, start).unwrap() else {
            panic!()
        };
        assert!(options.is_empty());
    }

    #[test]
    fn choices_that_say_nothing_are_no_choices() {
        let filled = json!({"title": "Check", "prompt": "Task", "wait": false, "agent": "agy",
            "speed": "", "worktree": null, "replaces": []});
        let ChildCall::Start { options, .. } = made(START_CHILD_TOOL, filled).unwrap() else {
            panic!()
        };
        assert_eq!(options, BTreeMap::from([("agent".into(), "agy".into())]));
        let chosen = json!({"title": "Check", "prompt": "Task", "wait": false, "speed": "1.5x",
            "worktree": "changes", "replaces": ["codex:a", " codex:b "]});
        let ChildCall::Start { options, .. } = made(START_CHILD_TOOL, chosen).unwrap() else {
            panic!()
        };
        assert_eq!(options[REPLACES], "codex:a\ncodex:b");
        assert_eq!((&*options[SPEED], &*options[WORKTREE]), ("1.5x", "changes"));
    }

    #[test]
    fn an_archive_says_which_children_it_is_about() {
        let archive = |arguments| made(ARCHIVE_CHILDREN_TOOL, arguments);
        assert!(archive(json!({})).unwrap_err().message.contains("all_read"));
        assert!(archive(json!({"ids": 3})).is_err());
        let one = archive(json!({"ids": "codex:a", "all_read": false, "except": []})).unwrap();
        let ChildCall::Archive { ids, all_read, .. } = one else {
            panic!()
        };
        assert_eq!((ids, all_read), (vec!["codex:a".to_owned()], false));
        let rest = archive(json!({"all_read": true, "except": ["codex:b"]})).unwrap();
        let ChildCall::Archive { ids, except, .. } = rest else {
            panic!()
        };
        assert_eq!(
            (ids.len(), except.as_slice()),
            (0, ["codex:b".to_owned()].as_slice())
        );
    }

    /// Every conversation pays for the definitions with each request.
    #[test]
    fn the_definitions_stay_short_and_few() {
        let tools = definitions(&Wording {
            agents: "codex, claude",
            longest_wait: Some(45),
        });
        let of = |name: &str| {
            let tool = tools.as_array().unwrap().iter();
            let mut tool = tool.filter(|tool| tool["name"] == name);
            tool.next().unwrap().to_string().len()
        };
        assert!(tools.as_array().unwrap().len() <= 7);
        assert!(of(LIST_CHILDREN_TOOL) + of(ARCHIVE_CHILDREN_TOOL) < 1100);
        assert!(
            tools.to_string().len() < 7 * 1024,
            "{}",
            tools.to_string().len()
        );
    }
}
